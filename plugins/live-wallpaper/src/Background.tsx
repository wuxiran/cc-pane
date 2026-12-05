// app.background：分屏区最底层的视频壁纸。遵守 docs/39 的视频禁区：原生 <video muted playsInline loop>，
// 不用 canvas / WebGL 画帧；声音一律走 MusicController 的独立 audio。
// 自下而上：视频（blur/scale 容器）→ 压暗遮罩 → 顶部渐变 scrim（同内置壁纸层）。
import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import type { PluginHost } from "../../types/host";
import { useBattery, useDocumentHidden, useMediaUrl, useSettings } from "./hooks";
import type { Runtime } from "./runtime";
import { videoConfigured, type WallpaperFit } from "./settings";
import { collectDeviceEnvironment, decideVideoPolicy, shouldPlayVideo } from "./videoPolicy";

export const VIDEO_FIT: Record<WallpaperFit, CSSProperties["objectFit"]> = {
  cover: "cover",
  contain: "contain",
  tile: "cover",
  center: "none",
};

export function createBackground(host: PluginHost, runtime: Runtime) {
  return function LiveWallpaperBackground() {
    const settings = useSettings(runtime);
    const viewMode = host.app.useViewMode();
    const windowFocused = host.app.useWindowFocused();
    const covered = host.backdrop.useCovered();
    const appearance = host.appearance.use();
    const documentHidden = useDocumentHidden();
    const url = useMediaUrl(runtime, videoConfigured(settings) ? settings.video : null);
    const battery = useBattery(settings.powerSaver === "auto");
    const device = useMemo(() => collectDeviceEnvironment(), []);
    const [failedUrl, setFailedUrl] = useState<string | null>(null);
    const videoRef = useRef<HTMLVideoElement | null>(null);

    const policy = decideVideoPolicy(settings.powerSaver, {
      ...device,
      prefersReducedMotion: appearance.reducedMotion,
      battery,
      decodeFailed: url !== null && failedUrl === url,
    });
    const active = videoConfigured(settings) && url !== null;
    const showVideo = active && policy.mode === "video";
    const play = shouldPlayVideo({
      autoplay: settings.autoplay,
      pauseWhenUnfocused: settings.pauseWhenUnfocused,
      viewMode,
      documentHidden,
      windowFocused,
      covered,
    });

    // 起停只跟低频信号（设置 / 视图 / 焦点 / 遮挡），不进 resize 等高频路径
    useEffect(() => {
      const video = videoRef.current;
      if (!video || !showVideo) return;
      video.playbackRate = settings.playbackRate;
      if (play) {
        void video.play().catch(() => {
          // 静音视频一般不会被拒；失败就停在首帧
        });
      } else {
        video.pause();
      }
    }, [showVideo, play, settings.playbackRate, url]);

    useEffect(() => {
      const video = videoRef.current;
      return () => video?.pause();
    }, [showVideo]);

    if (!active) return null;
    const blur = settings.blur > 0 ? settings.blur : 0;
    return (
      <div className="ccp-live-wallpaper" data-policy={policy.reason}>
        <div
          className="ccp-live-wallpaper-media"
          style={{ filter: blur > 0 ? `blur(${blur}px)` : undefined, transform: blur > 0 ? "scale(1.06)" : undefined }}
        >
          {showVideo && (
            <video
              ref={videoRef}
              className="ccp-live-wallpaper-video"
              style={{ opacity: settings.opacity, objectFit: VIDEO_FIT[settings.fit] }}
              src={url}
              muted
              playsInline
              loop
              preload="metadata"
              onError={() => setFailedUrl(url)}
            />
          )}
          {/* 省电 / 解码失败时不放视频：只留下面的压暗层 */}
        </div>
        {settings.dim > 0 && <div className="ccp-live-wallpaper-dim" style={{ opacity: settings.dim }} />}
        <div className="ccp-live-wallpaper-scrim" />
      </div>
    );
  };
}
