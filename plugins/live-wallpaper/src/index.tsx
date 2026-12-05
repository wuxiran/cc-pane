// 动态壁纸（live-wallpaper）：从 CC-Panes 内置壁纸搬出来的视频壁纸 + 背景音乐。
// - app.background：视频层（Background.tsx）
// - statusbar.item：音乐播放 / 暂停 / 下一首（StatusItem.tsx）
// - host.settings：设置面板（SettingsPanel.tsx）
// - 首次启用导入内置版的设置（legacy.ts，媒体文件宿主已复制好）
// 静态图片壁纸仍在 CC-Panes 设置 → 外观 → 壁纸。
import type { PluginHost } from "../../types/host";
import { createBackground } from "./Background";
import { importLegacyOnce } from "./legacy";
import { createRuntime } from "./runtime";
import { createSettingsPanel } from "./SettingsPanel";
import { createStatusItem } from "./StatusItem";
import "./styles.css";

export async function activate(host: PluginHost) {
  const runtime = createRuntime(host);
  try {
    const result = await importLegacyOnce(host.data);
    if (result.status === "imported") {
      host.notify(host.t("已导入原来的动态壁纸和背景音乐设置", "Imported your previous live wallpaper and music settings"), "success");
      if (result.missing.length > 0) {
        host.notify(
          host.t(`有 ${result.missing.length} 个原来的媒体文件找不到了，请在插件设置里重新选择`, `${result.missing.length} previous media file(s) are missing; pick them again in the plugin settings`),
          "warning",
        );
      }
    }
  } catch (error) {
    // 导入失败不影响使用：下次启用再试（没记标记）
    console.warn("[live-wallpaper] legacy import failed", error);
  }
  await runtime.settings.reload();

  host.register("app.background", createBackground(host, runtime));
  host.register("statusbar.item", createStatusItem(host, runtime));
  host.settings(createSettingsPanel(host, runtime));
  return () => runtime.dispose();
}
