// 插件页「设置」：动画强度（原 canvas 的动画设置菜单）+ 各层开关。
import { Button, Field, Select } from "@ccpanes/ui";
import type { PluginHost } from "../../types/host";
import { DEFAULT_SETTINGS, isIntensity, type CanvasEffectsSettings } from "./settings";
import type { SettingsApi } from "./useSettings";

type BoolKey = { [K in keyof CanvasEffectsSettings]: CanvasEffectsSettings[K] extends boolean ? K : never }[keyof CanvasEffectsSettings];

export function createSettingsPanel(host: PluginHost, settingsApi: SettingsApi) {
  return function CanvasEffectsSettingsPanel() {
    host.useLang();
    const { t } = host;
    const settings = settingsApi.use();

    const toggles: Array<{ key: BoolKey; label: string; hint: string }> = [
      { key: "enabled", label: t("启用画布特效", "Enable canvas effects"), hint: t("关掉后浮层什么都不画。", "When off, nothing is drawn over the panes.") },
      { key: "showPipes", label: t("管道连线", "Pipes"), hint: t("master 与 worker 窗格之间的连线。", "Lines between master and worker panes.") },
      { key: "ambientFlow", label: t("常驻流动粒子", "Ambient flow"), hint: t("没有事件时管道上也有缓慢流动的粒子；关掉更省电。", "Slow particles on every pipe even without events; turn off to save power.") },
      { key: "showLabels", label: t("载荷标签", "Payload labels"), hint: t("管道中点显示最新一条派发 / 消息 / 回报的摘要。", "Show the latest dispatch / message / report summary at the middle of a pipe.") },
      { key: "paneOutline", label: t("窗格状态描边", "Pane status outline"), hint: t("连线两端的窗格按会话状态描边。", "Outline connected panes by session status.") },
      { key: "connectPreview", label: t("连线握手预览", "Connection preview"), hint: t("新连线出现时先播一遍排队 → 流动 → 送达。", "Play queued → flowing → delivered once when a pipe appears.") },
      { key: "statusbarToggle", label: t("状态栏开关", "Status bar toggle"), hint: t("在状态栏放一个开关按钮。", "Show an on/off button in the status bar.") },
    ];

    return (
      <div className="ccp-cfx-settings">
        <Field
          label={t("动画强度", "Animation")}
          hint={t("系统开启「减少动态效果」时最多按「减弱」播放。", "Capped at Reduced when the system asks for reduced motion.")}
        >
          <Select
            value={settings.intensity}
            options={[
              { value: "full", label: t("完整", "Full") },
              { value: "reduced", label: t("减弱", "Reduced") },
              { value: "off", label: t("关闭", "Off") },
            ]}
            onChange={(value) => {
              if (isIntensity(value)) settingsApi.update({ intensity: value });
            }}
          />
        </Field>
        {toggles.map(({ key, label, hint }) => (
          <label key={key} className="ccp-cfx-toggle">
            <input
              type="checkbox"
              aria-label={label}
              checked={settings[key]}
              onChange={(event) => settingsApi.update({ [key]: event.target.checked })}
            />
            <span className="ccp-cfx-toggle-text">
              <span>{label}</span>
              <span className="ccp-cfx-toggle-hint">{hint}</span>
            </span>
          </label>
        ))}
        <div>
          <Button size="sm" onClick={() => settingsApi.update({ ...DEFAULT_SETTINGS })}>
            {t("恢复默认", "Reset to defaults")}
          </Button>
        </div>
      </div>
    );
  };
}
