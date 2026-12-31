import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import type { ChatTurn } from "./chatTurns";
import {
  buildFindPattern, collectFindTargets, firstMatchFrom, matchAt, ordinalOf, searchTargets, totalMatches,
  type FindHit, type FindMatch,
} from "./chatFindModel";
import { clearFindHighlights, collectFindRanges, renderedFindElements, scrollToRange, setFindHighlights, topVisibleTurn } from "./chatFindDom";
import { requestFindExpansion } from "./chatFindExpansion";

export interface ChatFindOptions {
  turns: ChatTurn[];
  scrollRef: RefObject<HTMLDivElement | null>;
  onReveal: (turnIndex: number) => void;
  onNavigate: () => void;
}

const STREAM_THROTTLE_MS = 250;
const REPAINT_THROTTLE_MS = 120;
/** 等目标回合渲染、折叠块展开的时限；过时不再滚，免得用户已经自己滚走。 */
const SCROLL_DEADLINE_MS = 2000;
const MAX_HIGHLIGHTS = 2000;
const NO_HITS: FindHit[] = [];

/** 流式期间 turns 每 16ms 换一次，查找不需要跟这么紧。 */
function useThrottled<T>(value: T, ms: number): T {
  const [held, setHeld] = useState(value);
  const latest = useRef(value);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  latest.current = value;
  useEffect(() => {
    if (timer.current || value === held) return;
    timer.current = setTimeout(() => { timer.current = null; setHeld(latest.current); }, ms);
  }, [value, held, ms]);
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current); timer.current = null; }, []);
  return held;
}

export function useChatFind(query: string, options: ChatFindOptions) {
  const { scrollRef } = options;
  const latest = useRef(options);
  latest.current = options;
  const owner = useRef({}).current;
  const turns = useThrottled(options.turns, STREAM_THROTTLE_MS);
  const targets = useMemo(() => collectFindTargets(turns), [turns]);
  const pattern = useMemo(() => buildFindPattern(query), [query]);
  const [result, setResult] = useState<{ pattern: RegExp | null; hits: FindHit[] }>({ pattern: null, hits: NO_HITS });
  const [active, setActive] = useState<FindMatch | null>(null);
  const searched = useRef<RegExp | null>(null);
  const scrollBefore = useRef(0);

  const activate = useCallback((hits: FindHit[], match: FindMatch | null) => {
    setActive(match);
    const hit = match && hits.find((candidate) => candidate.id === match.id);
    if (!hit) return;
    scrollBefore.current = Date.now() + SCROLL_DEADLINE_MS;
    const root = latest.current.scrollRef.current;
    if (root && root.scrollHeight > root.clientHeight) latest.current.onNavigate();
    latest.current.onReveal(hit.turnIndex);
    if (hit.expand.length > 0) requestFindExpansion(hit.expand);
  }, []);

  useEffect(() => {
    if (!pattern) {
      searched.current = null;
      setResult({ pattern: null, hits: NO_HITS });
      setActive(null);
      return;
    }
    return searchTargets(targets, pattern, (hits) => {
      setResult({ pattern, hits });
      if (searched.current !== pattern) {
        searched.current = pattern;
        const root = latest.current.scrollRef.current;
        activate(hits, firstMatchFrom(hits, root ? topVisibleTurn(root) : 0));
      } else {
        // 新内容到达：留在原来那一处；它没了才换，且不滚动。
        setActive((previous) => ordinalOf(hits, previous) >= 0 ? previous : matchAt(hits, 0));
      }
    });
  }, [targets, pattern, activate]);

  useEffect(() => {
    const root = scrollRef.current;
    const { pattern: current, hits } = result;
    if (!root || !current || hits.length === 0) { clearFindHighlights(owner); return; }
    const paint = () => {
      const rendered = renderedFindElements(root);
      const at = Math.max(0, hits.findIndex((hit) => hit.id === active?.id));
      const nearest = hits.map((hit, index) => ({ hit, distance: Math.abs(index - at) }))
        .filter(({ hit }) => rendered.has(hit.id)).sort((a, b) => a.distance - b.distance);
      const all: Range[] = [];
      let activeRange: Range | null = null;
      for (const { hit } of nearest) {
        const ranges = collectFindRanges(rendered.get(hit.id) ?? [], current);
        if (hit.id === active?.id) activeRange = ranges[Math.min(active.occurrence, ranges.length - 1)] ?? null;
        for (const range of ranges) if (range !== activeRange && all.length < MAX_HIGHLIGHTS) all.push(range);
        if (all.length >= MAX_HIGHLIGHTS) break;
      }
      setFindHighlights(owner, all, activeRange);
      if (activeRange && Date.now() < scrollBefore.current) {
        scrollBefore.current = 0;
        scrollToRange(root, activeRange);
      }
    };
    let timer: ReturnType<typeof setTimeout> | null = null;
    // 流式追加、展开折叠、翻出更早的回合都会换掉文本节点，跟着重画。
    const observer = new MutationObserver(() => {
      timer ??= setTimeout(() => { timer = null; paint(); }, Date.now() < scrollBefore.current ? 0 : REPAINT_THROTTLE_MS);
    });
    paint();
    observer.observe(root, { childList: true, characterData: true, subtree: true });
    return () => { observer.disconnect(); if (timer) clearTimeout(timer); };
  }, [result, active, owner, scrollRef]);

  useEffect(() => () => { clearFindHighlights(owner); requestFindExpansion([]); }, [owner]);

  const total = totalMatches(result.hits);
  const position = ordinalOf(result.hits, active);
  const move = useCallback((step: 1 | -1) => {
    if (total > 0) activate(result.hits, matchAt(result.hits, (Math.max(position, 0) + step + total) % total));
  }, [activate, result.hits, position, total]);

  return { total, position, searching: pattern !== result.pattern, move };
}
