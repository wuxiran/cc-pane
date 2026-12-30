// 查找命中折叠内容时通知对应的块展开（思考、子 agent）。
import { useEffect, useRef } from "react";
import { create } from "zustand";

export const useChatFindExpansion = create<{ ids: string[]; seq: number }>(() => ({ ids: [], seq: 0 }));

export function requestFindExpansion(ids: string[]): void {
  useChatFindExpansion.setState((state) => ({ ids, seq: state.seq + 1 }));
}

export function useFindExpansion(id: string, expand: () => void): void {
  const seq = useChatFindExpansion((state) => state.ids.includes(id) ? state.seq : 0);
  const latest = useRef(expand);
  latest.current = expand;
  useEffect(() => { if (seq > 0) latest.current(); }, [seq]);
}
