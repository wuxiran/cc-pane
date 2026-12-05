// 状态栏开关：点一下开 / 关画布特效（原 layoutbar 上的 canvas 切换按钮）。
import type { PluginHost } from "../../types/host";
import type { SettingsApi } from "./useSettings";

const ICON_PATH = "M5 6.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3Zm0 0v2.25A2.25 2.25 0 0 0 7.25 11h1.5M11 9.5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3Zm0-3a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM6.5 5h3";

export function createStatusbarToggle(host: PluginHost, settingsApi: SettingsApi) {
  return function CanvasEffectsToggle() {
    host.useLang();
    const settings = settingsApi.use();
    if (!settings.statusbarToggle) return null;
    const label = settings.enabled
      ? host.t("画布特效：开（点击关闭）", "Canvas effects: on (click to turn off)")
      : host.t("画布特效：关（点击开启）", "Canvas effects: off (click to turn on)");
    return (
      <button
        type="button"
        className="ccp-cfx-status"
        aria-pressed={settings.enabled}
        aria-label={label}
        title={label}
        data-enabled={settings.enabled}
        onClick={() => settingsApi.update({ enabled: !settings.enabled })}
      >
        <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" aria-hidden="true">
          <path d={ICON_PATH} />
        </svg>
      </button>
    );
  };
}
