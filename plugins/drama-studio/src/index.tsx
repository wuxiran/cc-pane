// 短剧制作台（drama-studio）：内置版迁成的官方插件。
// 数据在 plugin-data/drama-studio/（布局见 store.ts）；首次运行导入宿主导出的旧表 legacy-import.json。
import type { PluginHost } from "../../types/host";
import DramaStudio from "./DramaStudio";
import { translate } from "./i18n";
import { DramaStore } from "./store";
import "./styles.css";

export function activate(host: PluginHost) {
  const store = new DramaStore(host.data);
  const ready = store.importLegacyIfNeeded().then(
    (counts) => {
      if (counts) host.notify(translate(host.lang(), "legacyImported", { ...counts }), "success");
    },
    (error: unknown) => {
      const message = error instanceof Error ? error.message : String(error);
      host.notify(translate(host.lang(), "legacyImportFailed", { message }), "error");
    },
  );

  function DramaStudioView() {
    return <DramaStudio host={host} store={store} ready={ready} />;
  }

  host.register("activitybar.view", {
    id: "main",
    icon: "Clapperboard",
    title: { zh: "短剧制作台", en: "Drama Studio" },
    component: DramaStudioView,
  });
}
