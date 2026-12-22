// 流式 VT 序列钩子：在字节流进入终端仿真器之前，按 xterm.js parser API 的口径
// 识别 CSI / OSC 序列并派发给注册的处理器。
//
// 为什么需要：ghostty-web（libghostty-vt WASM）不暴露 parser 钩子，而应用依赖
// registerCsiHandler / registerOscHandler 回答 CPR / DA / Kitty keyboard 查询与
// OSC 4/10/11 颜色查询（见 terminalParserHandlers.ts）。本模块与具体引擎无关——
// 任何「把字节喂给黑盒仿真器」的引擎（含未来 daemon 侧屏幕模型 + 自研渲染器）都能复用。
//
// 语义：
//   - 处理器返回 true = 已处理：该序列从输出流中剔除（防止仿真器自己再应答一次）；
//     返回 false = 未处理：交给下一个处理器（后注册的先执行，与 xterm.js 一致），
//     全部 false 时序列原样透传给仿真器。
//   - 跨 chunk 的不完整序列会被暂存到下个 chunk 拼接后再判定，输出顺序不变。
//   - 传了 sink 时，处理器运行前先把它前面的文本交给 sink（写进仿真器）：CPR 之类
//     读仿真器状态的应答必须看到「序列之前的输出已生效」，与 xterm 顺序解析一致。
//   - OSC 只在 ident 有注册处理器时才缓冲 payload；未注册的 OSC（如 OSC 52 剪贴板、
//     大块数据）一律流式透传，不占内存。DCS / APC / PM / SOS 字符串内部不解析。
//   - 只识别 7-bit 引导（ESC [ / ESC ]），C1 8-bit 控制符原样透传。

export type CsiParams = (number | number[])[];
export type CsiHandler = (params: CsiParams) => boolean;
export type OscHandler = (data: string) => boolean;

export interface CsiHandlerId {
  /** 私有前缀，如 "?" / ">" / "<" / "="。 */
  prefix?: string;
  /** 中间字节（0x20-0x2f），如 "$" / " "。 */
  intermediates?: string;
  /** 结束字节，如 "n" / "c" / "u"。 */
  final: string;
}

export interface HookDisposable {
  dispose(): void;
}

const ESC = "\x1b";
const BEL = "\x07";
const MAX_CSI_LENGTH = 512;
const MAX_OSC_PAYLOAD = 1 << 20;

type State =
  | { kind: "ground" }
  | { kind: "esc" }
  | { kind: "csi" }
  | { kind: "oscIdent" }
  | { kind: "oscCapture"; ident: number; escPending: boolean }
  | { kind: "oscPassthrough"; escPending: boolean }
  | { kind: "stringPassthrough"; escPending: boolean };

function csiKey(id: CsiHandlerId): string {
  return `${id.prefix ?? ""}|${id.intermediates ?? ""}|${id.final}`;
}

/** 把 CSI 参数段解析成 xterm.js 形状：`;` 分隔参数，`:` 分隔子参数，空参数为 0。 */
export function parseCsiParams(raw: string): CsiParams {
  if (raw.length === 0) return [0];
  return raw.split(";").map((part) => {
    if (part.includes(":")) {
      return part.split(":").map((sub) => (sub === "" ? 0 : Number.parseInt(sub, 10) || 0));
    }
    return part === "" ? 0 : Number.parseInt(part, 10) || 0;
  });
}

interface ParsedCsi {
  prefix: string;
  params: string;
  intermediates: string;
  final: string;
}

/** body = ESC [ 之后、含结束字节在内的部分。 */
function splitCsiBody(body: string): ParsedCsi | null {
  let i = 0;
  let prefix = "";
  while (i < body.length && "<=>?".includes(body[i])) prefix += body[i++];
  let params = "";
  while (i < body.length && /[0-9:;]/.test(body[i])) params += body[i++];
  let intermediates = "";
  while (i < body.length && body.charCodeAt(i) >= 0x20 && body.charCodeAt(i) <= 0x2f) {
    intermediates += body[i++];
  }
  if (i !== body.length - 1) return null;
  return { prefix, params, intermediates, final: body[i] };
}

export class VtSequenceHooks {
  private readonly csiHandlers = new Map<string, CsiHandler[]>();
  private readonly oscHandlers = new Map<number, OscHandler[]>();
  /** 有处理器的 CSI 结束字节；其余序列（SGR / 光标移动等）走 skipUninteresting 快路径。 */
  private readonly csiFinals = new Set<number>();
  private state: State = { kind: "ground" };
  /** 暂存的、尚未判定是否透传的原始序列文本（含 ESC 引导）。 */
  private pending = "";
  /** OSC 捕获态下累积的 payload（ident; 之后的部分）。 */
  private oscPayload = "";
  /** 本次 process 调用的提前冲刷目标（见文件头）。 */
  private sink: ((text: string) => void) | null = null;
  private out = "";

  registerCsiHandler(id: CsiHandlerId, handler: CsiHandler): HookDisposable {
    this.csiFinals.add(id.final.charCodeAt(0));
    return addHandler(this.csiHandlers, csiKey(id), handler);
  }

  registerOscHandler(ident: number, handler: OscHandler): HookDisposable {
    return addHandler(this.oscHandlers, ident, handler);
  }

  get hasHandlers(): boolean {
    return this.csiHandlers.size > 0 || this.oscHandlers.size > 0;
  }

  /** 暂存中的不完整序列长度（测试 / 诊断用）。 */
  get pendingLength(): number {
    return this.pending.length;
  }

  /** 重置流状态（终端 reset 时调用）；已注册的处理器保留。 */
  reset(): void {
    this.state = { kind: "ground" };
    this.pending = "";
    this.oscPayload = "";
  }

  /**
   * 处理一段输入，返回应交给仿真器的文本（已剔除被处理的序列，可能暂扣不完整尾巴）。
   * 无处理器、且处于 ground 态时零拷贝直通。
   */
  process(chunk: string, sink?: (text: string) => void): string {
    if (!this.hasHandlers && this.state.kind === "ground" && this.pending.length === 0) {
      return chunk;
    }
    if (this.state.kind === "ground" && !chunk.includes(ESC)) return chunk;
    this.sink = sink ?? null;
    this.out = "";
    try {
      return this.scan(chunk);
    } finally {
      this.sink = null;
      this.out = "";
    }
  }

  /** 处理器运行前调用：把已确定要输出的文本先交给 sink。 */
  private flushBeforeDispatch(): void {
    if (this.sink && this.out.length > 0) {
      this.sink(this.out);
      this.out = "";
    }
  }

  private scan(chunk: string): string {
    let flushFrom = 0; // chunk 中尚未拷进 out 的起点（ground / passthrough 区段）
    for (let i = 0; i < chunk.length; i++) {
      const ch = chunk[i];
      const state = this.state;
      switch (state.kind) {
        case "ground":
          {
            const next = this.skipUninteresting(chunk, i);
            if (next > i) {
              i = next - 1; // 循环末尾 i++ 落在 next 上
              break;
            }
            this.out += chunk.slice(flushFrom, i);
            this.pending = ESC;
            this.state = { kind: "esc" };
          }
          break;
        case "esc":
          this.pending += ch;
          if (ch === "[") {
            this.state = { kind: "csi" };
          } else if (ch === "]") {
            this.state = { kind: "oscIdent" };
          } else if (ch === "P" || ch === "_" || ch === "^" || ch === "X") {
            this.out += this.pending;
            this.pending = "";
            flushFrom = i + 1;
            this.state = { kind: "stringPassthrough", escPending: false };
          } else if (ch === ESC) {
            // ESC ESC：前一个 ESC 作废透传，重新开始。
            this.out += ESC;
            this.pending = ESC;
          } else {
            this.out += this.pending;
            this.pending = "";
            flushFrom = i + 1;
            this.state = { kind: "ground" };
          }
          break;
        case "csi": {
          const code = ch.charCodeAt(0);
          if (ch === ESC) {
            this.out += this.pending;
            this.pending = ESC;
            this.state = { kind: "esc" };
            break;
          }
          this.pending += ch;
          if (code === 0x18 || code === 0x1a) {
            this.out += this.pending;
            this.pending = "";
            flushFrom = i + 1;
            this.state = { kind: "ground" };
          } else if (code >= 0x40 && code <= 0x7e) {
            if (!this.dispatchCsi(this.pending.slice(2))) this.out += this.pending;
            this.pending = "";
            flushFrom = i + 1;
            this.state = { kind: "ground" };
          } else if (this.pending.length > MAX_CSI_LENGTH) {
            this.out += this.pending;
            this.pending = "";
            flushFrom = i + 1;
            this.state = { kind: "ground" };
          }
          break;
        }
        case "oscIdent":
          this.pending += ch;
          if (ch === ";") {
            const ident = Number.parseInt(this.pending.slice(2, -1), 10);
            if (this.oscHandlers.has(ident)) {
              this.oscPayload = "";
              this.state = { kind: "oscCapture", ident, escPending: false };
            } else {
              this.out += this.pending;
              this.pending = "";
              flushFrom = i + 1;
              this.state = { kind: "oscPassthrough", escPending: false };
            }
          } else if (ch === BEL || ch === ESC || !/[0-9]/.test(ch)) {
            // 无 payload 的 OSC（如 ESC ] 104 BEL）或非法 ident：不拦截，按透传串继续。
            this.out += this.pending;
            this.pending = "";
            flushFrom = i + 1;
            this.state =
              ch === BEL
                ? { kind: "ground" }
                : { kind: "oscPassthrough", escPending: ch === ESC };
          }
          break;
        case "oscCapture":
          this.pending += ch;
          if (state.escPending) {
            if (ch === "\\") {
              this.flushBeforeDispatch();
              this.finishOsc(state.ident, (handled) => {
                if (!handled) this.out += this.pending;
              });
              flushFrom = i + 1;
            } else {
              // ESC 后非 ST：OSC 被打断，按 xterm 语义放弃，原样透传。
              this.out += this.pending;
              this.pending = "";
              this.oscPayload = "";
              flushFrom = i + 1;
              this.state = { kind: "ground" };
            }
          } else if (ch === BEL) {
            this.flushBeforeDispatch();
            this.finishOsc(state.ident, (handled) => {
              if (!handled) this.out += this.pending;
            });
            flushFrom = i + 1;
          } else if (ch === ESC) {
            state.escPending = true;
          } else {
            this.oscPayload += ch;
            if (this.oscPayload.length > MAX_OSC_PAYLOAD) {
              this.out += this.pending;
              this.pending = "";
              this.oscPayload = "";
              flushFrom = i + 1;
              this.state = { kind: "oscPassthrough", escPending: false };
            }
          }
          break;
        case "oscPassthrough":
        case "stringPassthrough":
          if (state.escPending) {
            state.escPending = false;
            if (ch === "\\") this.state = { kind: "ground" };
          } else if (ch === ESC) {
            state.escPending = true;
          } else if (ch === BEL && state.kind === "oscPassthrough") {
            this.state = { kind: "ground" };
          } else if ((ch === "\x18" || ch === "\x1a")) {
            this.state = { kind: "ground" };
          }
          break;
      }
    }
    const tailState = this.state.kind;
    if (tailState === "ground" || tailState === "oscPassthrough" || tailState === "stringPassthrough") {
      this.out += chunk.slice(flushFrom);
    }
    return this.out;
  }

  /**
   * ground 态快进：返回下一个必须交给状态机的 ESC 的位置（没有则为 chunk 末尾）。
   * 本块内完整、且结束字节没有处理器的 CSI 只扫描不拷贝——TUI 重绘里绝大多数是这种。
   */
  private skipUninteresting(chunk: string, from: number): number {
    let i = chunk.indexOf(ESC, from);
    while (i >= 0) {
      if (chunk.charCodeAt(i + 1) !== 0x5b) return i;
      let end = i + 2;
      let code = chunk.charCodeAt(end);
      while (code >= 0x20 && code <= 0x3f) code = chunk.charCodeAt(++end);
      // 非常规（被打断 / 跨块 / 含控制字符 / 超长）或可能有处理器：走状态机。
      const plain = code >= 0x40 && code <= 0x7e && end - i <= MAX_CSI_LENGTH && !this.csiFinals.has(code);
      if (!plain) return i;
      i = chunk.indexOf(ESC, end + 1);
    }
    return chunk.length;
  }

  private finishOsc(ident: number, onResult: (handled: boolean) => void): void {
    const handled = runHandlers(this.oscHandlers.get(ident), this.oscPayload);
    onResult(handled);
    this.pending = "";
    this.oscPayload = "";
    this.state = { kind: "ground" };
  }

  /** body = ESC [ 之后的部分（含结束字节）。返回是否已被处理（需剔除）。 */
  private dispatchCsi(body: string): boolean {
    // 快路径：按结束字节 + 前缀先查表，没有处理器（SGR / 光标移动等绝大多数序列）
    // 就直接透传——不冲刷 sink，避免把一次写入切成成百上千段喂 WASM。
    const parsed = splitCsiBody(body);
    if (!parsed) return false;
    const handlers = this.csiHandlers.get(
      csiKey({ prefix: parsed.prefix, intermediates: parsed.intermediates, final: parsed.final }),
    );
    if (!handlers) return false;
    this.flushBeforeDispatch();
    return runHandlers(handlers, parseCsiParams(parsed.params));
  }
}

function addHandler<K, H>(map: Map<K, H[]>, key: K, handler: H): HookDisposable {
  const list = map.get(key) ?? [];
  list.push(handler);
  map.set(key, list);
  return {
    dispose() {
      const current = map.get(key);
      if (!current) return;
      const index = current.indexOf(handler);
      if (index >= 0) current.splice(index, 1);
      if (current.length === 0) map.delete(key);
    },
  };
}

function runHandlers<T>(handlers: ((arg: T) => boolean)[] | undefined, arg: T): boolean {
  if (!handlers) return false;
  for (let i = handlers.length - 1; i >= 0; i--) {
    try {
      if (handlers[i](arg)) return true;
    } catch (error) {
      console.warn("[VtSequenceHooks] handler threw:", error);
    }
  }
  return false;
}
