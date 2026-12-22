// ghostty 引擎的写队列：WASM 解析是同步的，一次涌入几 MB 会把主线程占满几百毫秒。
// 这里按时间片解析（与 xterm WriteBuffer 同思路）：每个宏任务最多解析 SLICE_BUDGET_MS，
// 剩下的留到下一个宏任务，中间让浏览器渲染和处理输入。
//   - 时间片没用完时在 write() 调用栈内直接解析，小段输出（按键回显）零延迟；
//   - 用 MessageChannel 让出而不是 rAF / setTimeout：后台标签页里那两个会停摆或被限到 1 秒；
//   - 回调在对应数据解析完之后的微任务里触发，应用的写流控据此推进。
export type QueuedWriteData = string | Uint8Array;

export const SLICE_BUDGET_MS = 8;
/** 单次交给解析器的最大长度：决定时间片检查的粒度（16K 约 0.5ms）。 */
export const MAX_PIECE_LENGTH = 16 * 1024;

interface QueuedWrite {
  data: QueuedWriteData;
  offset: number;
  callback?: () => void;
}

export interface GhosttyWriteQueueOptions {
  /** 同步解析一段数据。 */
  sink: (data: QueuedWriteData) => void;
  /** 每解析完一批触发一次（先于该批的写回调）。 */
  onParsed: () => void;
  now?: () => number;
}

export class GhosttyWriteQueue {
  private readonly sink: (data: QueuedWriteData) => void;
  private readonly onParsed: () => void;
  private readonly now: () => number;
  private readonly channel = new MessageChannel();
  private queue: QueuedWrite[] = [];
  private spentMs = 0;
  private draining = false;
  private yieldScheduled = false;
  private disposed = false;

  constructor(options: GhosttyWriteQueueOptions) {
    this.sink = options.sink;
    this.onParsed = options.onParsed;
    this.now = options.now ?? (() => performance.now());
    this.channel.port1.onmessage = () => {
      this.yieldScheduled = false;
      this.spentMs = 0;
      this.drain(false);
    };
  }

  get pendingWrites(): number {
    return this.queue.length;
  }

  write(data: QueuedWriteData, callback?: () => void): void {
    if (this.disposed) return;
    this.queue.push({ data, offset: 0, callback });
    this.drain(false);
  }

  /** 立即解析完所有积压。resize / reset / 快照前调用，保证它们作用在最新画面上。 */
  flushSync(): void {
    this.drain(true);
  }

  dispose(): void {
    this.disposed = true;
    this.queue = [];
    this.channel.port1.onmessage = null;
    this.channel.port1.close();
    this.channel.port2.close();
  }

  private drain(ignoreBudget: boolean): void {
    // 解析钩子里又写入 / flush：由外层循环接着处理，避免乱序。
    if (this.draining || this.disposed) return;
    const callbacks: (() => void)[] = [];
    let parsed = false;
    this.draining = true;
    try {
      while (this.queue.length > 0 && !this.disposed && (ignoreBudget || this.spentMs < SLICE_BUDGET_MS)) {
        const entry = this.queue[0];
        const piece = nextPiece(entry);
        if (entry.offset >= entry.data.length) this.queue.shift();
        const startedAt = this.now();
        this.sink(piece);
        this.spentMs += this.now() - startedAt;
        parsed = true;
        if (entry.offset >= entry.data.length && entry.callback) callbacks.push(entry.callback);
      }
    } finally {
      this.draining = false;
      if (parsed) this.notify(callbacks);
      if (!this.disposed && (this.queue.length > 0 || this.spentMs > 0)) this.scheduleYield();
    }
  }

  private notify(callbacks: readonly (() => void)[]): void {
    queueMicrotask(() => {
      if (this.disposed) return;
      this.onParsed();
      for (const callback of callbacks) callback();
    });
  }

  private scheduleYield(): void {
    if (this.yieldScheduled) return;
    this.yieldScheduled = true;
    this.channel.port2.postMessage(null);
  }
}

function nextPiece(entry: QueuedWrite): QueuedWriteData {
  const { data, offset } = entry;
  let end = Math.min(data.length, offset + MAX_PIECE_LENGTH);
  if (typeof data === "string") {
    // 不把一个代理对（emoji 等）切成两半。
    const last = data.charCodeAt(end - 1);
    if (end < data.length && last >= 0xd800 && last <= 0xdbff) end--;
  }
  entry.offset = end;
  if (offset === 0 && end === data.length) return data;
  return typeof data === "string" ? data.slice(offset, end) : data.subarray(offset, end);
}
