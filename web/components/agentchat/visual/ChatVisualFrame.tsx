import { memo, useEffect, useMemo, useRef, useState } from "react";
import { SANDBOX_FRAME_PERMISSIONS, sandboxFrameThemeCss } from "@/lib/sandboxFrame";
import { useThemeStore } from "@/stores/useThemeStore";
import { buildChatVisualSrcDoc, readHeightMessage, type SanitizedVisual } from "./chatVisualDocument";

/** bridge 一直没报到（脚本被拦、文档没起来）时按失败处理。 */
export const CHAT_VISUAL_READY_TIMEOUT_MS = 10_000;

let nextFrameSequence = 1;

interface ChatVisualFrameProps {
  visual: SanitizedVisual;
  title: string;
  className?: string;
  height?: number;
  onHeight?: (height: number) => void;
  onFail: () => void;
}

export default memo(function ChatVisualFrame({
  visual, title, className, height, onHeight, onFail,
}: ChatVisualFrameProps) {
  const themeId = useThemeStore((state) => state.themeId);
  const isDark = useThemeStore((state) => state.isDark);
  const overrides = useThemeStore((state) => state.customOverrides);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const loadsRef = useRef(0);
  const callbacks = useRef({ onHeight, onFail });
  useEffect(() => {
    callbacks.current = { onHeight, onFail };
  });

  // 主题类名由 store 的订阅者写到 <html>，等一帧再取 token，避免拿到旧主题的颜色。
  const [themeCss, setThemeCss] = useState(sandboxFrameThemeCss);
  useEffect(() => {
    const frame = requestAnimationFrame(() => setThemeCss(sandboxFrameThemeCss()));
    return () => cancelAnimationFrame(frame);
  }, [themeId, isDark, overrides]);

  const doc = useMemo(() => {
    const frameId = `chat-visual-${nextFrameSequence++}`;
    return { frameId, html: buildChatVisualSrcDoc(visual, { frameId, themeCss, isDark }) };
  }, [visual, themeCss, isDark]);

  useEffect(() => {
    loadsRef.current = 0;
    const timer = setTimeout(() => callbacks.current.onFail(), CHAT_VISUAL_READY_TIMEOUT_MS);
    const handleMessage = (event: MessageEvent) => {
      const next = readHeightMessage(event, iframeRef.current?.contentWindow, doc.frameId);
      if (next === null) return;
      clearTimeout(timer);
      callbacks.current.onHeight?.(next);
    };
    window.addEventListener("message", handleMessage);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("message", handleMessage);
    };
  }, [doc]);

  return (
    <iframe
      key={doc.frameId}
      ref={iframeRef}
      title={title}
      sandbox={SANDBOX_FRAME_PERMISSIONS}
      referrerPolicy="no-referrer"
      srcDoc={doc.html}
      // 首次 load 是 srcdoc 自己；再来一次说明里面的内容跳走了，直接撤掉。
      onLoad={() => {
        loadsRef.current += 1;
        if (loadsRef.current > 1) callbacks.current.onFail();
      }}
      style={height === undefined ? undefined : { height }}
      className={className}
    />
  );
});
