// 挂载点：渲染登记到这里的插件组件，每个插件各包一层错误边界——
// 插件组件出错只停掉它自己（插件页显示原因），不影响主界面。
import { Component, type ReactNode } from "react";
import type { PluginSlotName } from "@/types/plugin";
import { usePluginRuntimeStore } from "./usePluginRuntimeStore";

class PluginBoundary extends Component<{ pluginId: string; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error: unknown) {
    usePluginRuntimeStore.getState().reportCrash(this.props.pluginId, error);
  }

  render() {
    return this.state.failed ? null : this.props.children;
  }
}

const SLOT_CLASS: Record<PluginSlotName, string> = {
  // 全窗口浮层：默认不吃鼠标，插件自己的元素要点击时设 pointer-events: auto
  "app.overlay": "pointer-events-none fixed inset-0 z-[60]",
  "statusbar.item": "flex items-center gap-1",
};

export default function PluginSlot({ name }: { name: PluginSlotName }) {
  const entries = usePluginRuntimeStore((s) => s.slots[name]);
  if (entries.length === 0) return null;
  return (
    <div className={SLOT_CLASS[name]} data-plugin-slot={name}>
      {entries.map(({ key, pluginId, Component: Plugin }) => (
        <PluginBoundary key={key} pluginId={pluginId}>
          <Plugin />
        </PluginBoundary>
      ))}
    </div>
  );
}

/** 插件自己的设置面板（插件页里展开时渲染）。 */
export function PluginSettingsPanel({ pluginId }: { pluginId: string }) {
  const Settings = usePluginRuntimeStore((s) => s.settings[pluginId]);
  if (!Settings) return null;
  return (
    <PluginBoundary pluginId={pluginId}>
      <Settings />
    </PluginBoundary>
  );
}
