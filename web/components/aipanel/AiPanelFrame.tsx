import { useEffect, useMemo, useRef } from "react";
import { toastErr } from "@/lib/feedback";
import i18n from "@/i18n";
import MarkdownPreview from "@/components/editor/MarkdownPreview";
import { SANDBOX_FRAME_PERMISSIONS, sandboxFrameCsp, sandboxFrameThemeCss } from "@/lib/sandboxFrame";
import { aiPanelService } from "@/services/aiPanelService";
import type { AiPanel } from "@/types/aiPanel";

export const AI_PANEL_BRIDGE_MESSAGE = "cc-panes:ai-panel-action";
export const AI_PANEL_PAYLOAD_MAX_BYTES = 4 * 1024;
const ACTION_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;

let nextBridgeSequence = 1;

/**
 * iframe 继承主窗口 CSP，正式版只放行 tauri.conf.json 里列出的脚本哈希，所以内容必须固定，
 * bridgeId 从 `<html>` 上读。改动后要同步 AI_PANEL_BRIDGE_HASH 与 tauri.conf.json（测试会校验）。
 */
export const AI_PANEL_BRIDGE = `(() => {
  const bridgeId = document.documentElement.dataset.bridgeId;
  const actionPattern = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;
  const maxPayloadBytes = 4096;
  document.addEventListener("click", (event) => {
    const origin = event.target instanceof Element ? event.target : null;
    const target = origin?.closest("[data-action]");
    if (!target) return;
    const action = target.getAttribute("data-action") || "";
    if (!actionPattern.test(action)) return;
    const rawPayload = target.getAttribute("data-payload");
    let payload;
    if (rawPayload !== null) {
      try {
        payload = JSON.parse(rawPayload);
      } catch {
        return;
      }
    }
    const serialized = payload === undefined ? "" : JSON.stringify(payload);
    if (new TextEncoder().encode(serialized).byteLength > maxPayloadBytes) return;
    window.parent.postMessage({
      type: "cc-panes:ai-panel-action",
      bridgeId,
      action,
      payload,
    }, "*");
  });
})();`;

export const AI_PANEL_BRIDGE_HASH = "'sha256-gySTWjqpE1GxsBSXvK8+z21RiYWPoi7Tu4lNIvQF3/c='";

export function buildAiPanelSrcDoc(content: string, bridgeId: string): string {
  return `<!doctype html>
<html data-bridge-id="${bridgeId}">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${sandboxFrameCsp("'unsafe-inline'")}">
<meta name="color-scheme" content="light dark">
<style>
:root{${sandboxFrameThemeCss()}color:var(--app-text-primary);background:var(--app-content);font-family:Inter,system-ui,sans-serif}
*{box-sizing:border-box}html,body{min-height:100%;margin:0}body{padding:16px}button,input,select,textarea{font:inherit}
</style>
<script>${AI_PANEL_BRIDGE}</script>
</head>
<body>${content}</body>
</html>`;
}

interface BridgeMessage {
  type: string;
  bridgeId: string;
  action: string;
  payload?: unknown;
}

function isBridgeMessage(value: unknown, bridgeId: string): value is BridgeMessage {
  if (!value || typeof value !== "object") return false;
  const message = value as Partial<BridgeMessage>;
  if (message.type !== AI_PANEL_BRIDGE_MESSAGE || message.bridgeId !== bridgeId) return false;
  if (typeof message.action !== "string" || !ACTION_PATTERN.test(message.action)) return false;
  try {
    const serialized = message.payload === undefined ? "" : JSON.stringify(message.payload);
    return new TextEncoder().encode(serialized).byteLength <= AI_PANEL_PAYLOAD_MAX_BYTES;
  } catch {
    return false;
  }
}

export default function AiPanelFrame({ panel }: { panel: AiPanel }) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const bridgeIdRef = useRef(`ai-panel-bridge-${nextBridgeSequence++}`);
  const srcDoc = useMemo(
    () => buildAiPanelSrcDoc(panel.content, bridgeIdRef.current),
    [panel.content],
  );

  useEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      if (event.source !== iframeRef.current?.contentWindow || event.origin !== "null") return;
      if (!isBridgeMessage(event.data, bridgeIdRef.current)) return;
      void aiPanelService
        .recordEvent(panel.panelId, event.data.action, event.data.payload)
        .catch(() => toastErr(i18n.t("aiPanel.eventFailed", { ns: "sidebar" })));
    };
    window.addEventListener("message", handleMessage);
    return () => window.removeEventListener("message", handleMessage);
  }, [panel.panelId]);

  if (panel.format === "markdown") {
    return <MarkdownPreview content={panel.content} />;
  }

  return (
    <iframe
      ref={iframeRef}
      title={panel.title}
      sandbox={SANDBOX_FRAME_PERMISSIONS}
      srcDoc={srcDoc}
      className="h-full w-full border-0 bg-[var(--app-content)]"
    />
  );
}
