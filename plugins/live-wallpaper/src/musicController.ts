// 背景音乐播放器，移植自内置版 web/utils/wallpaperMusic.ts + wallpaperMusicController.ts，加上播放列表。
//
// - 单个 HTMLAudioElement 流式解码（不用 Web Audio 解码整文件——大 mp3 吃内存）。
// - 换曲 / 起停淡入淡出（约 200ms）避免爆音。
// - 自动播放兜底：① 直接播；② 被拒（NotAllowedError）时挂一次性 pointerdown / keydown，用户点哪都能起播；
//   ③ 状态里 gestureNeeded=true，状态栏按钮高亮成显式入口。
// - 暂停规则：窗口隐藏一律暂停；失焦按 pauseWhenUnfocused（独立于视频的同名开关，默认不停）；
//   手动暂停后自动规则不再拉起，直到再点一次。
// - 播放列表：一首放完接下一首，放完最后一首时 loop 决定从头再来还是停下；只有一首时 loop 就是单曲循环。
//
// 不碰 DOM 全局：audio 工厂、可见性、焦点、手势、计时器都从 MusicEnvironment 注入，便于单测。

export interface AudioLike {
  src: string;
  volume: number;
  loop: boolean;
  readonly paused: boolean;
  preload: string;
  play(): Promise<void>;
  pause(): void;
  load(): void;
  removeAttribute(name: string): void;
  addEventListener(type: "ended", listener: () => void): void;
  removeEventListener(type: "ended", listener: () => void): void;
}

export interface MusicEnvironment {
  createAudio(): AudioLike;
  documentHidden(): boolean;
  windowFocused(): boolean;
  /** 下一次用户手势（pointerdown / keydown）时调用一次 fn，返回取消函数。 */
  onceUserGesture(fn: () => void): () => void;
  /** 淡入淡出时长，0 = 立即（测试用）。默认 200。 */
  fadeMs?: number;
}

export interface MusicTrack {
  url: string;
  title: string;
}

export interface MusicConfig {
  tracks: MusicTrack[];
  /** 0..1 */
  volume: number;
  loop: boolean;
  autoplay: boolean;
  pauseWhenUnfocused: boolean;
}

export interface MusicState {
  /** 配了能放的音乐（状态栏据此显示按钮）。 */
  available: boolean;
  playing: boolean;
  /** 自动播放被拒，等用户点一下。 */
  gestureNeeded: boolean;
  index: number;
  count: number;
  title: string | null;
}

const FADE_STEP_MS = 20;

const IDLE: MusicState = { available: false, playing: false, gestureNeeded: false, index: 0, count: 0, title: null };

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

export class MusicController {
  private audio: AudioLike | null = null;
  private config: MusicConfig | null = null;
  private index = 0;
  private currentUrl: string | null = null;
  /** 用户（或 autoplay）想不想放；手动暂停后为 false，自动规则不再拉起。 */
  private wantPlaying = false;
  private playing = false;
  private gestureNeeded = false;
  private cancelGesture: (() => void) | null = null;
  private fadeTimer: ReturnType<typeof setInterval> | null = null;
  /** 每次暂停 / 拆掉时加一：暂停之后才 resolve 的 play() 要立刻停掉。 */
  private pauseEpoch = 0;
  /** 换曲时等淡出结束才落到 audio 的新源。 */
  private pendingSrc: string | null = null;
  private state: MusicState = IDLE;
  private readonly listeners = new Set<() => void>();
  private readonly onEnded = () => this.handleEnded();

  constructor(private readonly env: MusicEnvironment) {}

  getState = (): MusicState => this.state;

  subscribe = (fn: () => void): (() => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };

  /** 设置或媒体地址变了时调用；null / 空列表 = 不放音乐。 */
  configure(next: MusicConfig | null): void {
    if (!next || next.tracks.length === 0) {
      this.teardown();
      this.config = null;
      this.wantPlaying = false;
      this.publish();
      return;
    }
    const previous = this.config;
    this.config = next;
    if (!previous) {
      // 从没配到配上：按 autoplay 决定要不要起播
      this.wantPlaying = next.autoplay;
      this.index = 0;
    } else {
      // 当前曲目还在列表里就接着放它，否则从头
      const at = this.currentUrl === null ? -1 : next.tracks.findIndex((track) => track.url === this.currentUrl);
      this.index = at >= 0 ? at : 0;
    }
    this.ensureSource();
    this.reconcile();
    this.publish();
  }

  /** 状态栏按钮：播放 / 暂停。 */
  toggle(): void {
    if (!this.config) return;
    if (this.playing) {
      this.wantPlaying = false;
      this.pauseNow();
    } else {
      this.wantPlaying = true;
      void this.tryPlay();
    }
    this.publish();
  }

  next(): void {
    this.step(1);
  }

  previous(): void {
    this.step(-1);
  }

  /** 窗口可见性 / 焦点变化时调用。 */
  handleEnvironmentChange(): void {
    this.reconcile();
    this.publish();
  }

  dispose(): void {
    this.teardown();
    this.config = null;
    this.listeners.clear();
  }

  // ---- 内部 ----

  private shouldPlayNow(): boolean {
    const config = this.config;
    if (!config || !this.wantPlaying) return false;
    if (this.env.documentHidden()) return false;
    if (config.pauseWhenUnfocused && !this.env.windowFocused()) return false;
    return true;
  }

  private reconcile(): void {
    if (this.shouldPlayNow()) {
      if (!this.playing) void this.tryPlay();
      // 换曲淡出中别把音量拉回来（会打断换曲），换完 tryPlay 自己会淡入
      else if (this.pendingSrc === null) this.fadeTo(this.targetVolume());
    } else {
      // 也要作废还在路上的 play()
      this.pauseNow();
    }
  }

  private targetVolume(): number {
    return clamp01(this.config?.volume ?? 0.5);
  }

  private element(): AudioLike {
    if (!this.audio) {
      const audio = this.env.createAudio();
      audio.preload = "auto";
      audio.addEventListener("ended", this.onEnded);
      this.audio = audio;
    }
    return this.audio;
  }

  /** 让 audio 指向当前曲目；loop 只在单曲时交给 audio 自己做（无缝）。 */
  private ensureSource(): void {
    const config = this.config;
    if (!config) return;
    const track = config.tracks[this.index];
    const audio = this.element();
    audio.loop = config.loop && config.tracks.length === 1;
    if (track.url === this.currentUrl) return;
    this.currentUrl = track.url;
    this.pendingSrc = track.url;
    if (this.playing) {
      // 淡出旧曲 → 换源 → 接着放（tryPlay 淡入）
      this.fadeTo(0, () => {
        this.applyPendingSrc();
        this.playing = false;
        void this.tryPlay();
      });
    } else {
      this.applyPendingSrc();
      audio.volume = this.targetVolume();
    }
  }

  /** 把待换的源落到 audio 上（换曲淡出被暂停等打断时也要落，否则 src 和 currentUrl 不一致）。 */
  private applyPendingSrc(): void {
    if (this.pendingSrc === null || !this.audio) return;
    this.audio.src = this.pendingSrc;
    this.pendingSrc = null;
  }

  private async tryPlay(): Promise<void> {
    if (!this.shouldPlayNow() || !this.audio || this.currentUrl === null) return;
    const epoch = this.pauseEpoch;
    const audio = this.audio;
    if (audio.paused) audio.volume = 0;
    try {
      await audio.play();
    } catch {
      if (epoch !== this.pauseEpoch) return;
      this.playing = false;
      this.gestureNeeded = true;
      this.armGestureRetry();
      this.publish();
      return;
    }
    if (epoch !== this.pauseEpoch || audio !== this.audio || !this.shouldPlayNow()) {
      audio.pause();
      return;
    }
    this.playing = true;
    this.gestureNeeded = false;
    this.fadeTo(this.targetVolume());
    this.publish();
  }

  private armGestureRetry(): void {
    if (this.cancelGesture) return;
    this.cancelGesture = this.env.onceUserGesture(() => {
      this.cancelGesture = null;
      void this.tryPlay();
    });
  }

  private pauseNow(): void {
    this.pauseEpoch++;
    this.playing = false;
    const audio = this.audio;
    if (!audio) return;
    if (this.pendingSrc !== null) {
      // 换曲淡出被打断：直接换源并停下
      this.clearFade();
      audio.pause();
      this.applyPendingSrc();
      return;
    }
    if (audio.paused) return;
    this.fadeTo(0, () => audio.pause());
  }

  private step(delta: number): void {
    const config = this.config;
    if (!config || config.tracks.length < 2) return;
    const count = config.tracks.length;
    this.index = (this.index + delta + count) % count;
    // 主动切歌意味着想听
    this.wantPlaying = true;
    this.ensureSource();
    if (!this.playing) void this.tryPlay();
    this.publish();
  }

  private handleEnded(): void {
    const config = this.config;
    if (!config) return;
    const count = config.tracks.length;
    if (count > 1 && (config.loop || this.index < count - 1)) {
      this.index = (this.index + 1) % count;
      // 上一首已自然停下：直接换源接着放
      this.playing = false;
      this.ensureSource();
      void this.tryPlay();
    } else if (!config.loop || count === 1) {
      // 列表放完（或单曲不循环）：停下，回到第一首
      this.playing = false;
      this.wantPlaying = false;
      this.index = 0;
      this.ensureSource();
    }
    this.publish();
  }

  private clearFade(): void {
    if (this.fadeTimer !== null) {
      clearInterval(this.fadeTimer);
      this.fadeTimer = null;
    }
  }

  private fadeTo(volume: number, onDone?: () => void): void {
    const audio = this.audio;
    this.clearFade();
    if (!audio) {
      onDone?.();
      return;
    }
    const fadeMs = this.env.fadeMs ?? 200;
    if (fadeMs <= 0) {
      audio.volume = clamp01(volume);
      onDone?.();
      return;
    }
    const from = audio.volume;
    const steps = Math.max(1, Math.round(fadeMs / FADE_STEP_MS));
    let step = 0;
    this.fadeTimer = setInterval(() => {
      step += 1;
      const ratio = Math.min(1, step / steps);
      audio.volume = clamp01(from + (volume - from) * ratio);
      if (ratio >= 1) {
        this.clearFade();
        onDone?.();
      }
    }, FADE_STEP_MS);
  }

  private teardown(): void {
    this.clearFade();
    this.cancelGesture?.();
    this.cancelGesture = null;
    this.pauseEpoch++;
    const audio = this.audio;
    if (audio) {
      audio.removeEventListener("ended", this.onEnded);
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
    }
    this.audio = null;
    this.currentUrl = null;
    this.pendingSrc = null;
    this.playing = false;
    this.gestureNeeded = false;
    this.index = 0;
  }

  private publish(): void {
    const config = this.config;
    const next: MusicState = config
      ? {
          available: true,
          playing: this.playing,
          gestureNeeded: this.gestureNeeded,
          index: this.index,
          count: config.tracks.length,
          title: config.tracks[this.index]?.title ?? null,
        }
      : IDLE;
    const prev = this.state;
    if (
      prev.available === next.available &&
      prev.playing === next.playing &&
      prev.gestureNeeded === next.gestureNeeded &&
      prev.index === next.index &&
      prev.count === next.count &&
      prev.title === next.title
    ) {
      return;
    }
    this.state = next;
    for (const fn of this.listeners) fn();
  }
}

/** 浏览器里的环境实现。 */
export function browserMusicEnvironment(): MusicEnvironment {
  return {
    createAudio: () => new Audio(),
    documentHidden: () => typeof document !== "undefined" && document.visibilityState === "hidden",
    windowFocused: () => typeof document === "undefined" || document.hasFocus(),
    onceUserGesture(fn) {
      if (typeof document === "undefined") return () => {};
      const handler = () => {
        cancel();
        fn();
      };
      const cancel = () => {
        document.removeEventListener("pointerdown", handler, true);
        document.removeEventListener("keydown", handler, true);
      };
      document.addEventListener("pointerdown", handler, true);
      document.addEventListener("keydown", handler, true);
      return cancel;
    },
  };
}
