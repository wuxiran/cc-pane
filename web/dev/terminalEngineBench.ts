// 终端引擎基准（引擎无关）：把夹具字节流分块写进目标引擎，测
//   - 吞吐：写入开始 → 最后一块解析完成且再过两帧（含渲染）的总耗时 → MB/s；
//   - 帧时间：期间 rAF 间隔的 p50 / p95 / max（主线程被解析 / 渲染卡住多久）；
//   - 内存：JS 堆增量（仅 Chromium 的 performance.memory）+ 引擎自报的额外内存（WASM 线性内存）。

export interface BenchTarget {
  name: string;
  /** 写入一块；callback 在该块被解析后调用（xterm 语义）。 */
  write(data: string, callback?: () => void): void;
  /** 引擎自报的非 JS 堆内存（如 WASM memory），字节。 */
  extraMemoryBytes?(): number;
}

export interface FrameStats {
  frames: number;
  p50: number;
  p95: number;
  max: number;
}

export interface BenchResult {
  engine: string;
  fixture: string;
  bytes: number;
  totalMs: number;
  mbPerSec: number;
  frame: FrameStats;
  jsHeapDeltaMb: number | null;
  extraMemoryMb: number | null;
}

export function percentile(sorted: readonly number[], p: number): number {
  if (sorted.length === 0) return 0;
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil((p / 100) * sorted.length) - 1));
  return sorted[index];
}

export function frameStats(timestamps: readonly number[]): FrameStats {
  // rAF 时间戳是帧起始时刻，可能早于同一帧里记下的 performance.now() 起点，先排序。
  const ordered = [...timestamps].sort((a, b) => a - b);
  const deltas: number[] = [];
  for (let i = 1; i < ordered.length; i++) deltas.push(ordered[i] - ordered[i - 1]);
  deltas.sort((a, b) => a - b);
  return {
    frames: deltas.length,
    p50: round(percentile(deltas, 50)),
    p95: round(percentile(deltas, 95)),
    max: round(deltas[deltas.length - 1] ?? 0),
  };
}

export function chunkString(data: string, chunkSize: number): string[] {
  const chunks: string[] = [];
  for (let i = 0; i < data.length; i += chunkSize) chunks.push(data.slice(i, i + chunkSize));
  return chunks;
}

function round(value: number, digits = 2): number {
  const factor = 10 ** digits;
  return Math.round(value * factor) / factor;
}

function nextFrame(): Promise<number> {
  return new Promise((resolve) => requestAnimationFrame(resolve));
}

function jsHeapBytes(): number | null {
  const memory = (performance as Performance & { memory?: { usedJSHeapSize: number } }).memory;
  return memory ? memory.usedJSHeapSize : null;
}

export interface RunBenchOptions {
  fixture: string;
  data: string;
  /** 每块字符数，模拟 PTY 分块（默认 16KB，与应用流控块同量级）。 */
  chunkSize?: number;
  /** 每块之间是否让出一个宏任务（更接近真实 IPC 到达节奏）。 */
  yieldBetweenChunks?: boolean;
}

export async function runBench(target: BenchTarget, options: RunBenchOptions): Promise<BenchResult> {
  const chunks = chunkString(options.data, options.chunkSize ?? 16 * 1024);
  const timestamps: number[] = [];
  let sampling = true;
  const sample = (time: number) => {
    timestamps.push(time);
    if (sampling) requestAnimationFrame(sample);
  };
  await nextFrame();
  const heapBefore = jsHeapBytes();
  requestAnimationFrame(sample);
  const start = performance.now();
  // 起点也记一笔：同步写入（ghostty 的 write 在调用栈内解析完）阻塞到第一帧之前的时长
  // 才会计入第一段帧间隔，否则会被漏掉。
  timestamps.push(start);
  await new Promise<void>((resolve) => {
    let index = 0;
    const pump = () => {
      const batchEnd = options.yieldBetweenChunks ? index + 1 : chunks.length;
      for (; index < batchEnd && index < chunks.length; index++) {
        const isLast = index === chunks.length - 1;
        target.write(chunks[index], isLast ? resolve : undefined);
      }
      if (index < chunks.length) setTimeout(pump, 0);
    };
    if (chunks.length === 0) resolve();
    else pump();
  });
  await nextFrame();
  await nextFrame();
  const totalMs = performance.now() - start;
  sampling = false;
  const heapAfter = jsHeapBytes();
  const bytes = new TextEncoder().encode(options.data).byteLength;
  const extra = target.extraMemoryBytes?.();
  return {
    engine: target.name,
    fixture: options.fixture,
    bytes,
    totalMs: round(totalMs, 1),
    mbPerSec: round(bytes / 1024 / 1024 / (totalMs / 1000)),
    frame: frameStats(timestamps),
    jsHeapDeltaMb: heapBefore !== null && heapAfter !== null ? round((heapAfter - heapBefore) / 1048576) : null,
    extraMemoryMb: extra !== undefined ? round(extra / 1048576) : null,
  };
}

export function formatBenchTable(results: readonly BenchResult[]): string {
  const header = "| engine | fixture | MB | total ms | MB/s | frames | p50 ms | p95 ms | max ms | JS heap +MB | WASM MB |";
  const sep = "|---|---|---|---|---|---|---|---|---|---|---|";
  const rows = results.map((r) =>
    [
      r.engine,
      r.fixture,
      round(r.bytes / 1048576),
      r.totalMs,
      r.mbPerSec,
      r.frame.frames,
      r.frame.p50,
      r.frame.p95,
      r.frame.max,
      r.jsHeapDeltaMb ?? "n/a",
      r.extraMemoryMb ?? "n/a",
    ].join(" | "),
  );
  return [header, sep, ...rows.map((row) => `| ${row} |`)].join("\n");
}
