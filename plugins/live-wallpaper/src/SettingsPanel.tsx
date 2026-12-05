// 插件设置面板（插件页这一行的「设置」）：视频壁纸 + 背景音乐播放列表。
// 文案、取值范围沿用内置版的壁纸设置分区。
import { useId, useState, type ReactNode } from "react";
import { Button, EmptyState, Field, Select } from "@ccpanes/ui";
import type { PluginHost } from "../../types/host";
import { useMediaUrl, useMusicState, useSettings } from "./hooks";
import { trackTitle, type Runtime } from "./runtime";
import {
  AUDIO_EXTENSIONS,
  FITS,
  isMediaReferenced,
  POWER_SAVERS,
  VIDEO_EXTENSIONS,
  type LiveWallpaperSettings,
  type MusicSettings,
  type PowerSaver,
  type WallpaperFit,
} from "./settings";

function Toggle({ label, hint, checked, onChange }: { label: ReactNode; hint?: ReactNode; checked: boolean; onChange: (checked: boolean) => void }) {
  const id = useId();
  return (
    <div className="ccp-lw-row">
      <label className="ccp-lw-toggle" htmlFor={id}>
        <input id={id} type="checkbox" checked={checked} onChange={(event) => onChange(event.target.checked)} />
        <span>{label}</span>
      </label>
      {hint && <span className="ccp-lw-hint">{hint}</span>}
    </div>
  );
}

function Slider(props: {
  label: ReactNode;
  hint?: ReactNode;
  value: number;
  min: number;
  max: number;
  step: number;
  format: (value: number) => string;
  onChange: (value: number) => void;
}) {
  return (
    <Field label={props.label} hint={props.hint}>
      <span className="ccp-lw-slider">
        <input
          type="range"
          min={props.min}
          max={props.max}
          step={props.step}
          value={props.value}
          onChange={(event) => props.onChange(Number(event.target.value))}
        />
        <span className="ccp-lw-slider-value">{props.format(props.value)}</span>
      </span>
    </Field>
  );
}

const percent = (value: number) => `${Math.round(value * 100)}%`;
const px = (value: number) => `${value}px`;

export function createSettingsPanel(host: PluginHost, runtime: Runtime) {
  const update = (mutate: (current: LiveWallpaperSettings) => LiveWallpaperSettings) =>
    runtime.settings.update(mutate).catch((error: unknown) => host.notify(error instanceof Error ? error.message : String(error), "error"));
  const set = <K extends keyof LiveWallpaperSettings>(key: K, value: LiveWallpaperSettings[K]) => update((s) => ({ ...s, [key]: value }));
  const setMusic = <K extends keyof MusicSettings>(key: K, value: MusicSettings[K]) =>
    update((s) => ({ ...s, music: { ...s.music, [key]: value } }));

  /** 换掉 / 移除媒体后，设置里不再引用的文件从 media/ 删掉，避免孤儿文件堆积。 */
  async function dropUnreferenced(names: Array<string | null>) {
    const current = runtime.settings.get();
    for (const name of names) {
      if (!name || isMediaReferenced(current, name)) continue;
      runtime.urls.forget(name);
      await host.media.remove(name).catch(() => false);
    }
  }

  async function importFiles(extensions: string[], filterName: string, multiple: boolean): Promise<string[]> {
    const paths = await host.files.pick({ multiple, filters: [{ name: filterName, extensions }] });
    const names: string[] = [];
    for (const path of paths) {
      const { name } = await host.media.import(path);
      names.push(name);
    }
    return names;
  }

  function useBusy() {
    const [busy, setBusy] = useState(false);
    const run = async (task: () => Promise<void>) => {
      setBusy(true);
      try {
        await task();
      } catch (error) {
        host.notify(host.t("导入失败：", "Import failed: ") + (error instanceof Error ? error.message : String(error)), "error");
      } finally {
        setBusy(false);
      }
    };
    return [busy, run] as const;
  }

  function VideoSection({ settings }: { settings: LiveWallpaperSettings }) {
    const [busy, run] = useBusy();
    const previewUrl = useMediaUrl(runtime, settings.video);
    const fitLabels: Record<WallpaperFit, string> = {
      cover: host.t("填充", "Cover"),
      contain: host.t("适应", "Contain"),
      tile: host.t("平铺", "Tile"),
      center: host.t("居中", "Center"),
    };
    const powerLabels: Record<PowerSaver, string> = {
      auto: host.t("自动", "Auto"),
      always: host.t("总是省电（不放视频）", "Always save power (no video)"),
      never: host.t("总是播放", "Always play"),
    };

    const pickVideo = () =>
      run(async () => {
        const [name] = await importFiles(VIDEO_EXTENSIONS, host.t("视频", "Video"), false);
        if (!name) return;
        const previous = runtime.settings.get().video;
        await update((s) => ({ ...s, enabled: true, video: name }));
        await dropUnreferenced([previous]);
      });
    const clearVideo = () =>
      run(async () => {
        const previous = runtime.settings.get().video;
        await update((s) => ({ ...s, enabled: false, video: null }));
        await dropUnreferenced([previous]);
      });

    return (
      <section className="ccp-lw-section">
        <h3>{host.t("视频壁纸", "Video wallpaper")}</h3>
        <Toggle label={host.t("启用视频壁纸", "Enable video wallpaper")} checked={settings.enabled} onChange={(checked) => void set("enabled", checked)} />
        <div className="ccp-lw-media-row">
          {previewUrl ? (
            <video className="ccp-lw-preview" src={previewUrl} muted playsInline preload="metadata" aria-label={host.t("预览", "Preview")} />
          ) : (
            <div className="ccp-lw-preview ccp-lw-preview-empty">{host.t("未选择视频", "No video")}</div>
          )}
          <div className="ccp-lw-actions">
            <Button size="sm" loading={busy} onClick={() => void pickVideo()}>
              {host.t("选择视频…", "Choose video…")}
            </Button>
            {settings.video && (
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => void clearVideo()}>
                {host.t("清除", "Clear")}
              </Button>
            )}
          </div>
        </div>
        <span className="ccp-lw-hint">
          {host.t(
            "导入后复制到插件数据目录，源文件可随意移动。视频静音循环播放，窗口隐藏、切走分屏或被浅色终端完全挡住时暂停。",
            "Imported into the plugin's data folder, so the original can move. The video loops muted and pauses when the window is hidden, you leave the pane view, or a light terminal fully covers it.",
          )}
        </span>
        <Field label={host.t("铺放方式", "Fit")}>
          <Select value={settings.fit} options={FITS.map((fit) => ({ value: fit, label: fitLabels[fit] }))} onChange={(value) => void set("fit", value as WallpaperFit)} />
        </Field>
        <Slider
          label={host.t("壁纸浓度", "Wallpaper strength")}
          hint={host.t("调低壁纸变淡、露出背景色。", "Lower values fade the wallpaper into the background color.")}
          value={settings.opacity}
          min={0.1}
          max={1}
          step={0.05}
          format={percent}
          onChange={(value) => void set("opacity", value)}
        />
        <Slider label={host.t("模糊", "Blur")} value={settings.blur} min={0} max={64} step={1} format={px} onChange={(value) => void set("blur", value)} />
        <Slider label={host.t("压暗", "Dim")} value={settings.dim} min={0} max={0.9} step={0.05} format={percent} onChange={(value) => void set("dim", value)} />
        <Slider
          label={host.t("终端底色浓度", "Terminal background opacity")}
          hint={host.t(
            "终端自己那层底色的浓度。调低视频更清楚，0% = 字直接浮在视频上。",
            "Strength of the terminal's own backdrop. Lowering it reveals more video; 0% puts the text straight on the video.",
          )}
          value={settings.terminalOpacity}
          min={0}
          max={1}
          step={0.05}
          format={percent}
          onChange={(value) => void set("terminalOpacity", value)}
        />
        <Slider
          label={host.t("面板玻璃模糊", "Panel glass blur")}
          hint={host.t("面板叠在视频上的磨砂强度，调大会把视频糊没。", "Frost on the panels over the video; high values wash it out.")}
          value={settings.glassBlur}
          min={0}
          max={24}
          step={1}
          format={px}
          onChange={(value) => void set("glassBlur", value)}
        />
        <Toggle label={host.t("自动播放视频", "Autoplay video")} checked={settings.autoplay} onChange={(checked) => void set("autoplay", checked)} />
        <Toggle label={host.t("窗口失焦时暂停", "Pause when unfocused")} checked={settings.pauseWhenUnfocused} onChange={(checked) => void set("pauseWhenUnfocused", checked)} />
        <Field
          label={host.t("省电策略", "Power saving")}
          hint={host.t("自动：系统开了减少动态效果、设备较弱或电池低于 30% 且没充电时不放视频。", "Auto: no video with reduced motion, on low-end devices, or on battery below 30%.")}
        >
          <Select
            value={settings.powerSaver}
            options={POWER_SAVERS.map((value) => ({ value, label: powerLabels[value] }))}
            onChange={(value) => void set("powerSaver", value as PowerSaver)}
          />
        </Field>
        <Slider
          label={host.t("播放速度", "Playback speed")}
          value={settings.playbackRate}
          min={0.25}
          max={2}
          step={0.25}
          format={(value) => `${value}x`}
          onChange={(value) => void set("playbackRate", value)}
        />
      </section>
    );
  }

  function Playlist({ settings }: { settings: LiveWallpaperSettings }) {
    const [busy, run] = useBusy();
    const state = useMusicState(runtime);
    const tracks = settings.music.tracks;
    const move = (index: number, delta: number) =>
      update((s) => {
        const next = [...s.music.tracks];
        const [item] = next.splice(index, 1);
        next.splice(index + delta, 0, item);
        return { ...s, music: { ...s.music, tracks: next } };
      });
    const remove = (name: string) =>
      run(async () => {
        await update((s) => ({ ...s, music: { ...s.music, tracks: s.music.tracks.filter((track) => track !== name) } }));
        await dropUnreferenced([name]);
      });
    const add = () =>
      run(async () => {
        const names = await importFiles(AUDIO_EXTENSIONS, host.t("音频", "Audio"), true);
        if (names.length === 0) return;
        await update((s) => ({ ...s, music: { ...s.music, enabled: true, tracks: [...s.music.tracks, ...names] } }));
      });

    return (
      <div className="ccp-lw-playlist">
        <div className="ccp-lw-playlist-header">
          <span className="ccp-lw-label">{host.t("播放列表", "Playlist")}</span>
          <Button size="sm" loading={busy} onClick={() => void add()}>
            {host.t("添加音乐…", "Add music…")}
          </Button>
        </div>
        {tracks.length === 0 ? (
          <EmptyState title={host.t("还没有音乐", "No music yet")} description={host.t("可以一次选多个文件，按顺序播放。", "Pick several files at once; they play in order.")} />
        ) : (
          <ol className="ccp-lw-tracks">
            {tracks.map((name, index) => (
              <li key={name} data-current={state.available && state.index === index ? "" : undefined}>
                <span className="ccp-lw-track-title" title={name}>
                  {trackTitle(name)}
                </span>
                <Button size="sm" variant="ghost" aria-label={host.t("上移", "Move up")} disabled={index === 0} onClick={() => void move(index, -1)}>
                  ↑
                </Button>
                <Button size="sm" variant="ghost" aria-label={host.t("下移", "Move down")} disabled={index === tracks.length - 1} onClick={() => void move(index, 1)}>
                  ↓
                </Button>
                <Button size="sm" variant="ghost" aria-label={host.t("移除", "Remove")} disabled={busy} onClick={() => void remove(name)}>
                  ×
                </Button>
              </li>
            ))}
          </ol>
        )}
      </div>
    );
  }

  function MusicSection({ settings }: { settings: LiveWallpaperSettings }) {
    const music = settings.music;
    const usingVideoAudio = music.useVideoAudio && settings.video !== null;
    return (
      <section className="ccp-lw-section">
        <h3>{host.t("背景音乐", "Background music")}</h3>
        <Toggle label={host.t("启用背景音乐", "Enable background music")} checked={music.enabled} onChange={(checked) => void setMusic("enabled", checked)} />
        {music.enabled && (
          <>
            {settings.video !== null && (
              <Toggle
                label={host.t("用视频自带的声音", "Use the video's own audio")}
                hint={host.t("勾选后忽略播放列表；视频画面仍静音播放，声音走独立音轨。", "Ignores the playlist; the video stays muted and the sound plays on a separate track.")}
                checked={music.useVideoAudio}
                onChange={(checked) => void setMusic("useVideoAudio", checked)}
              />
            )}
            {!usingVideoAudio && <Playlist settings={settings} />}
            <Slider label={host.t("音量", "Volume")} value={music.volume} min={0} max={1} step={0.05} format={percent} onChange={(value) => void setMusic("volume", value)} />
            <Toggle
              label={host.t("循环播放", "Loop")}
              hint={host.t("放完最后一首从头再来；只有一首时单曲循环。", "Start over after the last track; a single track repeats.")}
              checked={music.loop}
              onChange={(checked) => void setMusic("loop", checked)}
            />
            <Toggle label={host.t("自动播放", "Autoplay")} checked={music.autoplay} onChange={(checked) => void setMusic("autoplay", checked)} />
            <Toggle
              label={host.t("窗口失焦时暂停", "Pause when unfocused")}
              hint={host.t("与视频的同名开关相互独立。", "Independent from the video setting.")}
              checked={music.pauseWhenUnfocused}
              onChange={(checked) => void setMusic("pauseWhenUnfocused", checked)}
            />
            <span className="ccp-lw-hint">{host.t("状态栏有播放 / 暂停按钮。", "Play / pause from the status bar.")}</span>
          </>
        )}
      </section>
    );
  }

  return function LiveWallpaperSettingsPanel() {
    host.useLang();
    const settings = useSettings(runtime);
    return (
      <div className="ccp-lw-settings">
        <VideoSection settings={settings} />
        <MusicSection settings={settings} />
      </div>
    );
  };
}
