// panes.overlay 浮层：管道（SVG）+ 粒子（canvas）+ 标签 / 描边（DOM），三层叠在分屏区上。
// 没有连线时什么都不渲染；分屏区不可见（全屏页、canvas 模式）时卸载；窗口失焦时暂停所有动画。
import { useMemo, useSyncExternalStore } from "react";
import type { PluginHost } from "../../types/host";
import { collectEdges, panePositions } from "./geometry";
import { LabelLayer } from "./LabelLayer";
import { ParticleLayer } from "./ParticleLayer";
import { PipeLayer } from "./PipeLayer";
import type { PipeEventStore } from "./pipeEvents";
import { usePreviewEvents } from "./preview";
import { effectiveIntensity } from "./settings";
import type { UseSettings } from "./useSettings";

export function createOverlay(host: PluginHost, store: PipeEventStore, useSettings: UseSettings) {
  return function CanvasEffectsOverlay() {
    host.useLang();
    const settings = useSettings();
    const layout = host.layout.use();
    const appearance = host.appearance.use();
    const focused = host.app.useWindowFocused();
    const events = useSyncExternalStore(store.subscribe, store.get);

    const active = settings.enabled && layout.visible;
    const positions = useMemo(() => panePositions(layout.panes), [layout.panes]);
    const edges = useMemo(
      () => (active ? collectEdges(layout.edges, events, positions) : []),
      [active, layout.edges, events, positions],
    );
    const intensity = effectiveIntensity(settings.intensity, appearance);
    const paused = !focused;
    // 不随失焦开关：否则每次切回窗口都重播一遍握手
    const preview = usePreviewEvents(edges, settings.connectPreview && intensity !== "off");
    const rendered = useMemo(() => (preview.length === 0 ? events : [...events, ...preview]), [events, preview]);

    if (!active || edges.length === 0) return null;

    const className = [
      "ccp-canvas-fx",
      `ccp-cfx-anim-${intensity}`,
      paused ? "ccp-cfx-paused" : "",
      appearance.reducedMotion ? "ccp-cfx-reduced-motion" : "",
    ].filter(Boolean).join(" ");

    return (
      <div className={className} data-edge-count={edges.length} data-intensity={intensity} data-paused={paused || undefined}>
        {settings.showPipes && <PipeLayer edges={edges} events={rendered} positions={positions} />}
        <ParticleLayer
          edges={edges}
          events={rendered}
          positions={positions}
          intensity={intensity}
          ambientFlow={settings.ambientFlow}
          paused={paused}
          themeKey={appearance.themeId}
        />
        <LabelLayer
          panes={layout.panes}
          edges={edges}
          events={events}
          positions={positions}
          showLabels={settings.showLabels}
          paneOutline={settings.paneOutline}
          animate={intensity !== "off" && !paused}
          reduced={intensity === "reduced"}
          t={host.t}
        />
      </div>
    );
  };
}
