import { useCallback, useEffect, useState, type RefObject } from "react";
import { acquireVisualFrame, hideVisualFrame, releaseVisualFrame } from "./visualFrameBudget";

/** 预览块在视野附近时占一个 iframe 名额。`show` 供名额用完时手动显示。 */
export function useVisualFrameSlot(ref: RefObject<HTMLElement | null>, enabled: boolean) {
  const [id] = useState(() => Symbol("chat-visual"));
  const [live, setLive] = useState(false);

  useEffect(() => {
    const element = ref.current;
    if (!enabled || !element) return;
    let observer: IntersectionObserver | null = null;
    if (typeof IntersectionObserver === "undefined") {
      acquireVisualFrame(id, setLive);
    } else {
      observer = new IntersectionObserver(
        (entries) => {
          if (entries[entries.length - 1]?.isIntersecting) acquireVisualFrame(id, setLive);
          else hideVisualFrame(id);
        },
        // rootMargin 只对指定的滚动容器生效，缺省视口在嵌套滚动里不会外扩。
        { root: element.closest(".agent-chat-scroll"), rootMargin: "300px 0px" },
      );
      observer.observe(element);
    }
    return () => {
      observer?.disconnect();
      releaseVisualFrame(id);
      setLive(false);
    };
  }, [enabled, id, ref]);

  const show = useCallback(() => acquireVisualFrame(id, setLive, true), [id]);
  return { live, show };
}
