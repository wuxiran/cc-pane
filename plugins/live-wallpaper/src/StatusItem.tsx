// statusbar.item：背景音乐的播放 / 暂停（自动播放被拒时高亮成「点一下开始」），列表多于一首时加「下一首」。
import type { PluginHost } from "../../types/host";
import { useMusicState } from "./hooks";
import type { Runtime } from "./runtime";

const ICON_PROPS = { width: 12, height: 12, viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", strokeWidth: 2, strokeLinecap: "round", strokeLinejoin: "round", "aria-hidden": true } as const;

function MusicIcon({ playing }: { playing: boolean }) {
  return playing ? (
    <svg {...ICON_PROPS}>
      <rect x="6" y="5" width="4" height="14" rx="1" />
      <rect x="14" y="5" width="4" height="14" rx="1" />
    </svg>
  ) : (
    <svg {...ICON_PROPS}>
      <path d="M9 18V5l12-2v13" />
      <circle cx="6" cy="18" r="3" />
      <circle cx="18" cy="16" r="3" />
    </svg>
  );
}

function NextIcon() {
  return (
    <svg {...ICON_PROPS}>
      <polygon points="5 4 15 12 5 20 5 4" />
      <line x1="19" y1="5" x2="19" y2="19" />
    </svg>
  );
}

export function createStatusItem(host: PluginHost, runtime: Runtime) {
  return function LiveWallpaperMusicStatus() {
    host.useLang();
    const state = useMusicState(runtime);
    if (!state.available) return null;
    const label = state.gestureNeeded
      ? host.t("点击开始播放背景音乐", "Click to start background music")
      : state.playing
        ? host.t("暂停背景音乐", "Pause background music")
        : host.t("播放背景音乐", "Play background music");
    const title = state.title ? `${label} · ${state.title}` : label;
    return (
      <span className="ccp-live-wallpaper-status">
        <button
          type="button"
          className="ccp-live-wallpaper-status-btn"
          data-attention={state.gestureNeeded || undefined}
          aria-label={label}
          title={title}
          onClick={() => runtime.music.toggle()}
        >
          <MusicIcon playing={state.playing} />
        </button>
        {state.count > 1 && (
          <button
            type="button"
            className="ccp-live-wallpaper-status-btn"
            aria-label={host.t("下一首", "Next track")}
            title={host.t(`下一首（${state.index + 1}/${state.count}）`, `Next track (${state.index + 1}/${state.count})`)}
            onClick={() => runtime.music.next()}
          >
            <NextIcon />
          </button>
        )}
      </span>
    );
  };
}
