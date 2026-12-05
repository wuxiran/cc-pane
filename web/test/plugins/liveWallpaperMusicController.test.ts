// live-wallpaper 插件：背景音乐播放器（自动播放兜底、暂停规则、手动暂停、播放列表）。
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  MusicController,
  type AudioLike,
  type MusicConfig,
  type MusicEnvironment,
} from "../../../plugins/live-wallpaper/src/musicController";

class FakeAudio implements AudioLike {
  src = "";
  volume = 1;
  loop = false;
  preload = "";
  paused = true;
  rejectPlay = false;
  playCalls = 0;
  private ended: (() => void) | null = null;
  play = vi.fn(async () => {
    this.playCalls++;
    if (this.rejectPlay) throw new DOMException("blocked", "NotAllowedError");
    this.paused = false;
  });
  pause = vi.fn(() => {
    this.paused = true;
  });
  load = vi.fn();
  removeAttribute = vi.fn((name: string) => {
    if (name === "src") this.src = "";
  });
  addEventListener(_type: "ended", listener: () => void) {
    this.ended = listener;
  }
  removeEventListener() {
    this.ended = null;
  }
  finish() {
    this.paused = true;
    this.ended?.();
  }
}

const flush = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

function track(name: string) {
  return { url: `asset://${name}.mp3`, title: name };
}

function config(patch: Partial<MusicConfig> = {}): MusicConfig {
  return { tracks: [track("a")], volume: 0.4, loop: true, autoplay: true, pauseWhenUnfocused: false, ...patch };
}

describe("MusicController", () => {
  let audio: FakeAudio;
  let hidden: boolean;
  let focused: boolean;
  let gesture: (() => void) | null;
  let env: MusicEnvironment;
  let controller: MusicController;

  beforeEach(() => {
    audio = new FakeAudio();
    hidden = false;
    focused = true;
    gesture = null;
    env = {
      createAudio: () => audio,
      documentHidden: () => hidden,
      windowFocused: () => focused,
      onceUserGesture: (fn) => {
        gesture = fn;
        return () => {
          gesture = null;
        };
      },
      fadeMs: 0,
    };
    controller = new MusicController(env);
  });

  it("没配音乐时不可用，也不建 audio", () => {
    controller.configure(null);
    controller.configure(config({ tracks: [] }));
    expect(controller.getState().available).toBe(false);
    expect(audio.play).not.toHaveBeenCalled();
  });

  it("autoplay：配上就播，音量到位；单曲 + 循环交给 audio.loop", async () => {
    controller.configure(config());
    await flush();
    expect(audio.src).toBe("asset://a.mp3");
    expect(audio.loop).toBe(true);
    expect(audio.volume).toBe(0.4);
    expect(controller.getState()).toMatchObject({ available: true, playing: true, gestureNeeded: false, title: "a" });
  });

  it("autoplay 关闭时不自动播，点按钮才播", async () => {
    controller.configure(config({ autoplay: false }));
    await flush();
    expect(audio.play).not.toHaveBeenCalled();
    controller.toggle();
    await flush();
    expect(controller.getState().playing).toBe(true);
  });

  it("自动播放被拒：标记 gestureNeeded，用户下一次点击时重试起播", async () => {
    audio.rejectPlay = true;
    controller.configure(config());
    await flush();
    expect(controller.getState()).toMatchObject({ playing: false, gestureNeeded: true });
    expect(gesture).not.toBeNull();

    audio.rejectPlay = false;
    gesture!();
    await flush();
    expect(controller.getState()).toMatchObject({ playing: true, gestureNeeded: false });
  });

  it("窗口隐藏一律暂停，恢复可见后接着放", async () => {
    controller.configure(config());
    await flush();
    hidden = true;
    controller.handleEnvironmentChange();
    expect(audio.pause).toHaveBeenCalled();
    expect(controller.getState().playing).toBe(false);

    hidden = false;
    controller.handleEnvironmentChange();
    await flush();
    expect(controller.getState().playing).toBe(true);
  });

  it("失焦：默认继续放；开了 pauseWhenUnfocused 才暂停", async () => {
    controller.configure(config());
    await flush();
    focused = false;
    controller.handleEnvironmentChange();
    expect(controller.getState().playing).toBe(true);

    controller.configure(config({ pauseWhenUnfocused: true }));
    await flush();
    expect(controller.getState().playing).toBe(false);
    focused = true;
    controller.handleEnvironmentChange();
    await flush();
    expect(controller.getState().playing).toBe(true);
  });

  it("手动暂停后，焦点 / 可见性变化不再自动拉起", async () => {
    controller.configure(config());
    await flush();
    controller.toggle();
    expect(controller.getState().playing).toBe(false);
    hidden = true;
    controller.handleEnvironmentChange();
    hidden = false;
    controller.handleEnvironmentChange();
    await flush();
    expect(controller.getState().playing).toBe(false);
  });

  it("暂停条件成立后才 resolve 的 play() 会被立即停掉", async () => {
    let resolvePlay: () => void = () => {};
    audio.play.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolvePlay = () => {
            audio.paused = false;
            resolve();
          };
        }),
    );
    controller.configure(config());
    hidden = true; // 还没真正开始窗口就隐藏了
    controller.handleEnvironmentChange();
    resolvePlay();
    await flush();
    expect(audio.paused).toBe(true);
    expect(controller.getState().playing).toBe(false);
  });

  it("改音量即时生效，不重新加载曲目", async () => {
    controller.configure(config());
    await flush();
    const plays = audio.playCalls;
    controller.configure(config({ volume: 0.9 }));
    await flush();
    expect(audio.volume).toBe(0.9);
    expect(audio.src).toBe("asset://a.mp3");
    expect(audio.playCalls).toBe(plays);
  });

  describe("播放列表", () => {
    it("一首放完接下一首，最后一首后按 loop 从头再来", async () => {
      controller.configure(config({ tracks: [track("a"), track("b")] }));
      await flush();
      expect(audio.loop).toBe(false);
      audio.finish();
      await flush();
      expect(audio.src).toBe("asset://b.mp3");
      expect(controller.getState()).toMatchObject({ index: 1, playing: true, title: "b" });
      audio.finish();
      await flush();
      expect(audio.src).toBe("asset://a.mp3");
      expect(controller.getState().index).toBe(0);
    });

    it("不循环：放完最后一首停下并回到第一首", async () => {
      controller.configure(config({ tracks: [track("a"), track("b")], loop: false }));
      await flush();
      audio.finish();
      await flush();
      audio.finish();
      await flush();
      expect(controller.getState()).toMatchObject({ index: 0, playing: false });
      expect(audio.src).toBe("asset://a.mp3");
    });

    it("next / previous 循环切歌并开始播放", async () => {
      controller.configure(config({ tracks: [track("a"), track("b"), track("c")], autoplay: false }));
      await flush();
      controller.next();
      await flush();
      expect(controller.getState()).toMatchObject({ index: 1, playing: true });
      expect(audio.src).toBe("asset://b.mp3");
      controller.previous();
      controller.previous();
      await flush();
      expect(controller.getState().index).toBe(2);
      expect(audio.src).toBe("asset://c.mp3");
    });

    it("改列表时当前曲目还在就接着放它", async () => {
      controller.configure(config({ tracks: [track("a"), track("b")] }));
      await flush();
      controller.next();
      await flush();
      controller.configure(config({ tracks: [track("b"), track("a"), track("c")] }));
      await flush();
      expect(controller.getState()).toMatchObject({ index: 0, title: "b", count: 3 });
      expect(audio.src).toBe("asset://b.mp3");
    });
  });

  it("关掉音乐：释放 audio，状态回到不可用", async () => {
    controller.configure(config());
    await flush();
    controller.configure(null);
    expect(audio.pause).toHaveBeenCalled();
    expect(audio.removeAttribute).toHaveBeenCalledWith("src");
    expect(controller.getState().available).toBe(false);
  });

  it("订阅者在状态变化时收到通知", async () => {
    const listener = vi.fn();
    controller.subscribe(listener);
    controller.configure(config());
    await flush();
    expect(listener).toHaveBeenCalled();
  });
});

describe("MusicController 淡入淡出", () => {
  it("放着的时候换曲：淡出旧曲 → 换源 → 淡入；中途改音量不会打断换曲", async () => {
    vi.useFakeTimers();
    try {
      const audio = new FakeAudio();
      const controller = new MusicController({
        createAudio: () => audio,
        documentHidden: () => false,
        windowFocused: () => true,
        onceUserGesture: () => () => {},
        fadeMs: 200,
      });
      controller.configure(config({ tracks: [track("a"), track("b")] }));
      await flush();
      await vi.advanceTimersByTimeAsync(300);
      expect(audio.volume).toBeCloseTo(0.4);

      controller.next();
      controller.configure(config({ tracks: [track("a"), track("b")], volume: 0.6 }));
      expect(audio.src).toBe("asset://a.mp3"); // 还在淡出
      await vi.advanceTimersByTimeAsync(300);
      await flush();
      await vi.advanceTimersByTimeAsync(300);
      expect(audio.src).toBe("asset://b.mp3");
      expect(audio.volume).toBeCloseTo(0.6);
      expect(controller.getState()).toMatchObject({ playing: true, index: 1 });
    } finally {
      vi.useRealTimers();
    }
  });

  it("换曲淡出时被暂停：源照样换掉并停下", async () => {
    vi.useFakeTimers();
    try {
      const audio = new FakeAudio();
      const controller = new MusicController({
        createAudio: () => audio,
        documentHidden: () => false,
        windowFocused: () => true,
        onceUserGesture: () => () => {},
        fadeMs: 200,
      });
      controller.configure(config({ tracks: [track("a"), track("b")] }));
      await flush();
      controller.next();
      controller.toggle();
      expect(audio.src).toBe("asset://b.mp3");
      expect(audio.paused).toBe(true);
      await vi.advanceTimersByTimeAsync(500);
      await flush();
      expect(controller.getState()).toMatchObject({ playing: false, index: 1 });
      expect(audio.paused).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });
});
