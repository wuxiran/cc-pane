// 终端引擎对照 / 基准用的字节流夹具（与引擎无关，xterm / ghostty / 未来自研引擎共用）。
// 全部是确定性生成器：同参数同输出，便于基准可重复、单测可断言。
// 注意：CJK 字符一律用码点生成，不在源码里写字面量（noRawText 守卫只看非注释行）。

const ESC = "\x1b";
const CSI = `${ESC}[`;

/** 确定性伪随机（mulberry32）。 */
export function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const cp = (...codes: number[]) => String.fromCodePoint(...codes);

/** 中文 / 日文 / 韩文样本（宽字符）。 */
export const CJK_SAMPLES = [
  cp(0x4e2d, 0x6587, 0x7ec8, 0x7aef), // 中文终端
  cp(0x65e5, 0x672c, 0x8a9e), // 日本語
  cp(0xd55c, 0xad6d, 0xc5b4), // 한국어
  cp(0x5168, 0x89d2, 0xff21, 0xff22), // 全角ＡＢ
];

/** emoji：单码点、肤色修饰、ZWJ 家庭、国旗、变体选择符。 */
export const EMOJI_SAMPLES = [
  cp(0x1f600),
  cp(0x1f44d, 0x1f3fd),
  cp(0x1f468, 0x200d, 0x1f469, 0x200d, 0x1f467),
  cp(0x1f1e8, 0x1f1f3),
  cp(0x2764, 0xfe0f),
];

/** 组合字符：e + 重音、韩文字母组合、天城文。 */
export const COMBINING_SAMPLES = [
  `e${cp(0x0301)}`,
  `a${cp(0x0308, 0x0304)}`,
  cp(0x1100, 0x1161, 0x11a8),
  cp(0x0915, 0x094d, 0x0937),
];

const WORDS = ["cargo", "build", "Compiling", "warning:", "src/lib.rs", "ok", "test", "result", "done", "fn"];

/** 大量普通输出：带 16 / 256 色 SGR 的日志行，约 targetBytes 字节。 */
export function throughputFixture(targetBytes = 4 * 1024 * 1024, seed = 1): string {
  const rand = seededRandom(seed);
  const parts: string[] = [];
  let size = 0;
  let line = 0;
  while (size < targetBytes) {
    const words: string[] = [];
    const count = 4 + Math.floor(rand() * 12);
    for (let i = 0; i < count; i++) words.push(WORDS[Math.floor(rand() * WORDS.length)]);
    const color = rand() < 0.3 ? `${CSI}38;5;${Math.floor(rand() * 256)}m` : `${CSI}3${1 + Math.floor(rand() * 6)}m`;
    const text = `${color}${String(line).padStart(6, "0")}${CSI}0m ${words.join(" ")}\r\n`;
    parts.push(text);
    size += text.length;
    line++;
  }
  return parts.join("");
}

function truecolor(r: number, g: number, b: number): string {
  return `${CSI}38;2;${r};${g};${b}m`;
}

/**
 * Claude Code / Codex 风格的全屏 TUI 重绘：进入备用屏、隐藏光标、每帧定位重画
 * 边框 + 列表 + 状态栏（256 色 / 真彩 / 粗体 / 下划线 / 反显），最后退出备用屏。
 */
export function tuiRedrawFixture(frames = 200, cols = 100, rows = 30): string {
  const parts: string[] = [`${CSI}?1049h${CSI}?25l${CSI}?2004h`];
  const spinner = ["|", "/", "-", "\\"];
  for (let frame = 0; frame < frames; frame++) {
    parts.push(`${CSI}H`);
    parts.push(`${CSI}1m${truecolor(215, 119, 87)}+${"-".repeat(cols - 2)}+${CSI}0m`);
    for (let row = 2; row < rows - 2; row++) {
      const selected = row === 2 + (frame % (rows - 5));
      const label = `${String(row).padStart(3)} item ${frame}:${row} ${CJK_SAMPLES[row % CJK_SAMPLES.length]}`;
      parts.push(`${CSI}${row};1H${CSI}38;5;${(row * 7) % 256}m|${CSI}0m `);
      parts.push(selected ? `${CSI}7m${label}${CSI}27m` : label);
      parts.push(`${CSI}K${CSI}${row};${cols}H|`);
    }
    parts.push(`${CSI}${rows - 1};1H${CSI}4m${spinner[frame % 4]} Thinking${CSI}24m ${CSI}2m(esc to interrupt)${CSI}0m${CSI}K`);
    parts.push(`${CSI}${rows};1H${CSI}48;2;40;40;40m${truecolor(200, 200, 200)} > ${"x".repeat(frame % 40)}${CSI}K${CSI}0m`);
  }
  parts.push(`${CSI}?2004l${CSI}?25h${CSI}?1049l`);
  return parts.join("");
}

/** CJK / emoji / 组合字符宽度夹具：每行一个样本，后跟 `|` 作对齐标尺。 */
export function unicodeWidthFixture(): string {
  const lines = [...CJK_SAMPLES, ...EMOJI_SAMPLES, ...COMBINING_SAMPLES].map(
    (sample, index) => `${String(index).padStart(2)} ${sample}|`,
  );
  return `${lines.join("\r\n")}\r\n`;
}

/** 超宽行：用于 resize / reflow 对照（软换行是否在加宽后合并）。 */
export function wideLinesFixture(lineCount = 20, width = 240): string {
  const lines: string[] = [];
  for (let i = 0; i < lineCount; i++) {
    let text = `L${String(i).padStart(2, "0")}:`;
    while (text.length < width) text += String.fromCharCode(97 + (text.length % 26));
    lines.push(text);
  }
  return `${lines.join("\r\n")}\r\n`;
}

export interface EngineFixture {
  id: string;
  label: string;
  build: () => string;
  /** 回放后要依次施加的尺寸（reflow 夹具用）。 */
  resizeSteps?: { cols: number; rows: number }[];
}

export const ENGINE_FIXTURES: EngineFixture[] = [
  { id: "throughput", label: "Large output (4 MB, SGR colors)", build: () => throughputFixture() },
  { id: "tui", label: "TUI redraw (alt screen, 200 frames)", build: () => tuiRedrawFixture() },
  { id: "unicode", label: "CJK / emoji / combining width", build: () => unicodeWidthFixture() },
  {
    id: "reflow",
    label: "Wide lines + resize / reflow",
    build: () => wideLinesFixture(),
    resizeSteps: [
      { cols: 60, rows: 24 },
      { cols: 160, rows: 30 },
      { cols: 100, rows: 30 },
    ],
  },
];
