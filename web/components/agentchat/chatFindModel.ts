// 对话内查找的数据侧：在整段对话（含未渲染的回合）里数匹配。
// 不搜工具卡的参数和输出——量大、默认折叠，且各卡渲染形态不同，没法可靠定位。
import type { AgentChatItem } from "@/types/agentChat";
import type { AssistantBlock, ChatTurn } from "./chatTurns";
import { BLOCK_BREAK, markdownPlainText } from "./chatPlainText";

export interface FindTarget {
  item: AgentChatItem;
  turnIndex: number;
  /** 命中后要展开的折叠块（子 agent、思考）。 */
  expand: string[];
}

export interface FindHit {
  id: string;
  turnIndex: number;
  expand: string[];
  count: number;
  /** 这一条的第一处匹配在全部匹配里的序号。 */
  start: number;
}

export interface FindMatch { id: string; occurrence: number }

export function buildFindPattern(query: string): RegExp | null {
  const words = query.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return null;
  return new RegExp(words.map((word) => word.replace(/[\\^$.*+?()[\]{}|/]/g, "\\$&")).join("\\s+"), "giu");
}

export function collectFindTargets(turns: readonly ChatTurn[]): FindTarget[] {
  const targets: FindTarget[] = [];
  const visit = (blocks: readonly AssistantBlock[], turnIndex: number, parents: string[]) => {
    for (const block of blocks) {
      if (block.kind === "subagent") visit(block.blocks, turnIndex, [...parents, block.id]);
      else if (block.kind === "thought") targets.push({ item: block.item, turnIndex, expand: [...parents, block.item.id] });
      else if (block.kind === "text" || block.kind === "plan") targets.push({ item: block.item, turnIndex, expand: parents });
    }
  };
  turns.forEach((turn, turnIndex) => {
    if (turn.kind === "assistant") visit(turn.blocks, turnIndex, []);
    else if (turn.kind === "user" || !turn.item.handoff) targets.push({ item: turn.item, turnIndex, expand: [] });
  });
  return targets;
}

// store 里的条目不可变：内容没变就是同一个对象，流式期间只有最后一条要重新解析。
const markdownTexts = new WeakMap<AgentChatItem, string>();

/** 解析 Markdown 前先粗筛：原文去掉标记符号后，连查询里最长的词都没有就不用解析。 */
function mayContain(raw: string, pattern: RegExp): boolean {
  const longest = (pattern.source.match(/[\p{L}\p{N}]+/gu) ?? []).filter((word) => word !== "s").sort((a, b) => b.length - a.length)[0];
  return !longest || new RegExp(longest, "iu").test(raw.replace(/[*_~`\\]/g, ""));
}

function searchableText(item: AgentChatItem, pattern: RegExp): string {
  switch (item.type) {
    case "user":
    case "thought":
    case "notice":
      return item.text ?? "";
    case "plan":
      return item.entries.map((entry) => entry.content).join(BLOCK_BREAK);
    case "assistant": {
      let text = markdownTexts.get(item);
      if (text === undefined) {
        if (!mayContain(item.text, pattern)) return "";
        text = markdownPlainText(item.text);
        markdownTexts.set(item, text);
      }
      return text;
    }
    default:
      return "";
  }
}

export function countMatches(item: AgentChatItem, pattern: RegExp): number {
  return searchableText(item, pattern).match(pattern)?.length ?? 0;
}

const SLICE_MS = 12;

/** 分片扫描，长对话首次解析不卡输入；第一片同步跑，短对话立刻出结果。返回取消函数。 */
export function searchTargets(targets: readonly FindTarget[], pattern: RegExp, done: (hits: FindHit[]) => void): () => void {
  const hits: FindHit[] = [];
  let index = 0;
  let total = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const step = () => {
    timer = null;
    const deadline = performance.now() + SLICE_MS;
    while (index < targets.length) {
      const { item, turnIndex, expand } = targets[index++];
      const count = countMatches(item, pattern);
      if (count > 0) {
        hits.push({ id: item.id, turnIndex, expand, count, start: total });
        total += count;
      }
      if (performance.now() > deadline && index < targets.length) {
        timer = setTimeout(step, 0);
        return;
      }
    }
    done(hits);
  };
  step();
  return () => { if (timer) clearTimeout(timer); };
}

export function totalMatches(hits: readonly FindHit[]): number {
  const last = hits[hits.length - 1];
  return last ? last.start + last.count : 0;
}

export function matchAt(hits: readonly FindHit[], ordinal: number): FindMatch | null {
  const hit = hits.find((candidate) => ordinal < candidate.start + candidate.count);
  return hit && ordinal >= 0 ? { id: hit.id, occurrence: ordinal - hit.start } : null;
}

export function ordinalOf(hits: readonly FindHit[], match: FindMatch | null): number {
  const hit = match && hits.find((candidate) => candidate.id === match.id);
  return hit && match ? hit.start + Math.min(match.occurrence, hit.count - 1) : -1;
}

/** 从当前看到的回合往后找第一处；后面没有就取前面最近的一处。 */
export function firstMatchFrom(hits: readonly FindHit[], turnIndex: number): FindMatch | null {
  const hit = hits.find((candidate) => candidate.turnIndex >= turnIndex);
  return hit ? { id: hit.id, occurrence: 0 } : matchAt(hits, totalMatches(hits) - 1);
}
