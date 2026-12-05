// 画布特效：把原内置 canvas 模式的管道 / 粒子 / 数据流可视化搬成插件，画在 panes.overlay 上。
// 数据：host.layout（窗格几何 + 编排父子连线）、host.layout.onPipeEvent（master ↔ worker 管道事件）。
// 构建：npm run build:plugins → src-tauri/resources/plugins/canvas-effects/web.js
import type { PluginHost } from "../../types/host";
import { createOverlay } from "./Overlay";
import { createPipeEventStore } from "./pipeEvents";
import { createSettingsPanel } from "./SettingsPanel";
import { createStatusbarToggle } from "./StatusbarToggle";
import { createSettingsApi } from "./useSettings";
import "./styles.css";

export function activate(host: PluginHost) {
  const store = createPipeEventStore();
  const settingsApi = createSettingsApi(host);

  // 浮层没挂载（关掉、不在分屏）时也收事件：回到分屏时还在 5 秒保留期内的事件照常显示
  host.layout.onPipeEvent((event) => store.push(event));
  host.onDispose(() => store.dispose());

  host.register("panes.overlay", createOverlay(host, store, settingsApi.use));
  host.register("statusbar.item", createStatusbarToggle(host, settingsApi));
  host.settings(createSettingsPanel(host, settingsApi));
}
