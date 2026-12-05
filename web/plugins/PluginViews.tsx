// 插件的活动栏全屏视图：活动栏图标 + 主区图层。主区图层和内置全屏视图一样 keep-alive
// （首次打开时挂载，之后只切换可见性），每个插件各包一层错误边界。
import type { CSSProperties } from "react";
import {
  AudioLines,
  BookOpen,
  Bot,
  Brush,
  Camera,
  Clapperboard,
  Compass,
  FileText,
  Film,
  FlaskConical,
  Gamepad2,
  Gauge,
  Globe,
  Image,
  LayoutDashboard,
  Library,
  Lightbulb,
  ListTodo,
  type LucideIcon,
  Map as MapIcon,
  MessageSquare,
  Music,
  NotebookPen,
  Palette,
  PenTool,
  Puzzle,
  Rocket,
  Sparkles,
  Star,
  Terminal,
  Video,
  Wallpaper,
  Wand2,
  Zap,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { PluginBoundary } from "./PluginSlot";
import { usePluginRuntimeStore, type PluginViewEntry } from "./usePluginRuntimeStore";

/** 插件能按名字用的 lucide 图标（只打包这一小组，免得把整个图标库拉进主包）。新增时同步 docs/plugins.md。 */
export const PLUGIN_ICONS: Readonly<Record<string, LucideIcon>> = {
  AudioLines,
  BookOpen,
  Bot,
  Brush,
  Camera,
  Clapperboard,
  Compass,
  FileText,
  Film,
  FlaskConical,
  Gamepad2,
  Gauge,
  Globe,
  Image,
  LayoutDashboard,
  Library,
  Lightbulb,
  ListTodo,
  Map: MapIcon,
  MessageSquare,
  Music,
  NotebookPen,
  Palette,
  PenTool,
  Puzzle,
  Rocket,
  Sparkles,
  Star,
  Terminal,
  Video,
  Wallpaper,
  Wand2,
  Zap,
};

/** kebab-case（"book-open"）和 PascalCase（"BookOpen"）都认。 */
export function resolvePluginIcon(name: string): LucideIcon | null {
  const pascal = name.includes("-")
    ? name.split("-").map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join("")
    : name;
  return PLUGIN_ICONS[pascal] ?? null;
}

/** 活动栏图标：lucide 名字，或一段 `<svg>`（插件受信，按原样插入，`currentColor` 跟随主题）。 */
export function PluginViewIcon({ icon, className }: { icon: string; className?: string }) {
  const trimmed = icon.trim();
  if (trimmed.startsWith("<svg")) {
    return (
      <span
        aria-hidden
        className={`inline-flex items-center justify-center [&>svg]:h-full [&>svg]:w-full ${className ?? ""}`}
        dangerouslySetInnerHTML={{ __html: trimmed }}
      />
    );
  }
  const Icon = resolvePluginIcon(trimmed) ?? Puzzle;
  return <Icon className={className} />;
}

export function pluginViewTitle(entry: PluginViewEntry, language: string): string {
  return language.toLowerCase().startsWith("zh") ? entry.spec.title.zh : entry.spec.title.en;
}

/** 活动栏里插件视图的入口数据（标题跟随界面语言）。 */
export function usePluginViewEntries() {
  const { i18n } = useTranslation();
  const views = usePluginRuntimeStore((s) => s.views);
  const appViewMode = useActivityBarStore((s) => s.appViewMode);
  const toggle = useActivityBarStore((s) => s.togglePluginView);
  const language = i18n.resolvedLanguage ?? i18n.language ?? "en";
  return views.map((entry) => ({
    entry,
    title: pluginViewTitle(entry, language),
    active: appViewMode === entry.mode,
    open: () => toggle(entry.mode as `plugin:${string}:${string}`),
  }));
}

interface PluginMainViewsProps {
  activeMode: string;
  isMounted: (mode: string) => boolean;
  background: string;
}

/** 主区里的插件视图图层，放在 MainViewSwitcher 的舞台里。 */
export function PluginMainViews({ activeMode, isMounted, background }: PluginMainViewsProps) {
  const views = usePluginRuntimeStore((s) => s.views);
  return (
    <>
      {views.filter((entry) => isMounted(entry.mode)).map((entry) => {
        const active = entry.mode === activeMode;
        const style: CSSProperties = {
          background,
          opacity: active ? 1 : 0,
          pointerEvents: active ? "auto" : "none",
          zIndex: active ? 1 : 0,
        };
        const View = entry.spec.component;
        return (
          <div
            key={entry.key}
            className="main-view-layer absolute inset-0 overflow-hidden"
            data-main-view={entry.mode}
            aria-hidden={!active}
            inert={!active}
            style={style}
          >
            <PluginBoundary pluginId={entry.pluginId}>
              <View />
            </PluginBoundary>
          </div>
        );
      })}
    </>
  );
}
