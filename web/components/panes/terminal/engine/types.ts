// 终端引擎统一接口（收口第一阶段）。
//
// 应用层（TerminalView 及其 hooks / helpers）只依赖这里的类型；具体实现放在
// engine/<kind>/ 目录，目前唯一的实现是 engine/xterm/XtermEngine。只有 engine/xterm/
// 下的文件（加测试与 lib/vendor/xterm-serialize）可以 import `@xterm/*`，由
// web/test/terminalEngineBoundary.test.ts 钉住。
//
// 设计取舍：
//   - 与 VT 语义直接对应的概念（cols/rows、normal/alternate 两块缓冲、行/单元格读取、
//     光标、viewport、write 回调、onData/onRender 事件、选区、焦点）沿用业界通行命名，
//     形状刻意保持为 xterm 公开 API 的**结构子集**——这样存量的结构化消费者
//     （replay / checkpoint / link provider 等）与喂真 xterm 的单测都不用改语义。
//   - xterm 独有的东西不进接口：parser 钩子收口为 onOsc / onCsi；addon（fit / serialize /
//     unicode11 / webgl / image）收口为 fitter / snapshot() / enableUnicode11() /
//     createRendererController() / attachInlineImages()；私有 API（_core 量格、cell 尺寸、
//     鼠标编码）收口为 remeasureCellSize() / getCellSize() / snapshot()。
//   - 后续引擎用 capabilities 声明不支持的能力，调用方据此隐藏 UI 而不是崩溃。
import type { TerminalRendererMode } from "@/types/settings";
import type { ActiveTerminalRenderer } from "../../terminalRenderer";
import type { TerminalThemePalette } from "../../terminalTheme";

/** "xterm" = 默认；"ghostty" = 实验（libghostty-vt WASM + Canvas，见 engine/ghostty/）。 */
export type TerminalEngineKind = "xterm" | "ghostty";

export interface TerminalDisposable {
  dispose(): void;
}

/** 引擎事件：注册监听，返回可释放句柄。 */
export type TerminalEngineEvent<T> = (listener: (event: T) => void) => TerminalDisposable;

/** 引擎能力声明。后续引擎把不支持的能力置 false，UI 据此隐藏入口。 */
export interface TerminalEngineCapabilities {
  /** GPU 渲染器（WebGL）；false 时 rendererMode 设置只剩 DOM 语义。 */
  gpuRenderer: boolean;
  /** 内联图片（OSC 1337 / SIXEL）。 */
  inlineImages: boolean;
  /** 全量 VT 快照 snapshot()：休眠 / checkpoint 上传依赖它。 */
  serialize: boolean;
  /** registerLinkProvider：本地路径链接 / localhost 预览链接。 */
  linkProvider: boolean;
  /** OSC 8 超链接（构造期 osc8LinkHandler）。 */
  hyperlinks: boolean;
  /** onOsc / onCsi 解析钩子（CPR / DA / OSC 颜色查询应答）。 */
  parserHooks: boolean;
  /** 缓冲区内搜索。当前没有任何引擎接入搜索。 */
  search: boolean;
  /** 原生选区（getSelection / selectAll / clearSelection）。 */
  selection: boolean;
  /** Unicode 11 宽度表（CJK / emoji 宽字符）。 */
  unicode11: boolean;
  /** 需要应用的输入兜底（macOS DOM 输入兜底 / Linux IME 守卫）；自己接住全部文字输入的引擎为 false，否则会重复上屏。 */
  inputFallback: boolean;
}

export interface TerminalBufferCell {
  getChars(): string;
  getWidth(): number;
}

export interface TerminalBufferLine {
  readonly length: number;
  readonly isWrapped: boolean;
  translateToString(trimRight?: boolean, startColumn?: number, endColumn?: number): string;
  getCell(x: number, cell?: TerminalBufferCell): TerminalBufferCell | undefined;
}

/** 一块屏幕缓冲（normal = 主屏含 scrollback，alternate = 全屏 TUI 备用屏）。 */
export interface TerminalBuffer {
  readonly type: "normal" | "alternate";
  readonly cursorX: number;
  readonly cursorY: number;
  readonly viewportY: number;
  readonly baseY: number;
  readonly length: number;
  getLine(y: number): TerminalBufferLine | undefined;
  /** 供逐格遍历复用的空单元格对象。 */
  getNullCell(): TerminalBufferCell;
}

export interface TerminalBufferNamespace {
  /** 当前活动缓冲。 */
  readonly active: TerminalBuffer;
}

export interface TerminalCellPosition {
  x: number;
  y: number;
}

/** 链接范围：1-based 列 / 1-based 缓冲行（与 provideLinks 的行号同一坐标系）。 */
export interface TerminalLinkRange {
  start: TerminalCellPosition;
  end: TerminalCellPosition;
}

export interface TerminalLink {
  range: TerminalLinkRange;
  text: string;
  decorations?: { pointerCursor: boolean; underline: boolean };
  activate(event: MouseEvent, text: string): void;
  hover?(event: MouseEvent, text: string): void;
  leave?(event: MouseEvent, text: string): void;
  dispose?(): void;
}

/** 文本链接识别器：给定 1-based 缓冲行，异步回调该行上的链接。 */
export interface TerminalLinkProvider {
  provideLinks(bufferLineNumber: number, callback: (links: TerminalLink[] | undefined) => void): void;
}

/** OSC 8 超链接处理器（构造期传入）。 */
export interface TerminalOsc8LinkHandler {
  allowNonHttpProtocols?: boolean;
  activate(event: MouseEvent, uri: string, range: TerminalLinkRange): void;
}

/** CSI 序列标识：`ESC [ <prefix> params <intermediates> <final>`。 */
export interface TerminalCsiIdentifier {
  prefix?: string;
  intermediates?: string;
  final: string;
}

/** 解析钩子返回 true = 已消费（引擎不再做默认处理）。 */
export type TerminalCsiHandler = (params: (number | number[])[]) => boolean | Promise<boolean>;
export type TerminalOscHandler = (data: string) => boolean | Promise<boolean>;

/** 容器适配：按宿主尺寸算网格并应用。被动镜像会换成「按 PTY 网格缩字号」的替身。 */
export interface TerminalFitter {
  fit(): void;
  proposeDimensions(): { cols: number; rows: number } | undefined;
}

export interface TerminalCellSize {
  width: number;
  height: number;
}

export type TerminalEngineCursorStyle = "block" | "underline" | "bar";

/** 运行期可改的选项（赋值即生效）。 */
export interface TerminalEngineOptions {
  theme?: Partial<TerminalThemePalette>;
  fontSize?: number;
  fontFamily?: string;
  cursorStyle?: TerminalEngineCursorStyle;
  cursorBlink?: boolean;
  scrollback?: number;
  disableStdin?: boolean;
  allowTransparency?: boolean;
}

/** 构造期选项。默认值的真源在 useTerminalInstanceInit（各引擎原样采用）。 */
export interface TerminalEngineCreateOptions {
  fontSize: number;
  fontFamily: string;
  cursorStyle: TerminalEngineCursorStyle;
  cursorBlink: boolean;
  scrollback: number;
  theme: TerminalThemePalette;
  /** WCAG 对比度兜底阈值（见 terminalContrast.ts）。 */
  minimumContrastRatio: number;
  /** Windows ConPTY build 号；0 / 缺省 = 非 Windows 或未知。 */
  windowsConptyBuildNumber?: number;
  osc8LinkHandler?: TerminalOsc8LinkHandler;
}

export type TerminalEngineLogger = (event: string, payload?: Record<string, unknown>) => void;

export interface TerminalRendererDiagnostics {
  activeRenderer: ActiveTerminalRenderer;
  requestedMode: TerminalRendererMode;
  decisionReason: string;
  contextLossCount: number;
  atlasClearCount: number;
  atlasChangeCount: number;
  atlasCanvasCount: number;
  /** 因当时画不出来而被推迟、尚未补上的 atlas 重绘次数（>0 说明存在花屏风险窗口）。 */
  atlasRefreshDeferredCount: number;
  webglRecreateCount: number;
  lastError: string | null;
  lastDevicePixelRatio: number;
  webglRenderer: string | null;
  webglVendor: string | null;
  webglDisabledAfterContextLoss: boolean;
}

/** 渲染器控制（GPU / DOM 切换、降档、图集修复）。无 GPU 渲染器的引擎可给 no-op 实现。 */
export interface TerminalRendererController {
  configure: (mode: TerminalRendererMode) => void;
  dispose: () => void;
  repaint: (reason: string) => void;
  /** 切布局等：丢掉 WebGL skip 缓存再整屏 refresh，避免隐藏期间的旧 UV。 */
  refreshDisplay: (reason: string) => boolean;
  clearTextureAtlas: (reason: string) => boolean;
  recreateWebgl: (reason: string) => boolean;
  /**
   * 后台降档：释放 WebGL context（含 16 上限的槽位），保持 DOM 渲染。
   * 挂起期间 `configure` 只记账不重建 WebGL（防设置变更/壁纸翻转打穿挂起）。
   */
  suspendWebgl: (reason: string) => void;
  resumeWebgl: (reason: string) => void;
  getDiagnostics: () => TerminalRendererDiagnostics;
  getActiveRenderer: () => ActiveTerminalRenderer;
}

export interface TerminalRendererControllerOptions {
  logger: TerminalEngineLogger;
  onRendererChanged: (reason: string, diagnostics: TerminalRendererDiagnostics) => void;
}

export interface TerminalInlineImageOptions {
  /** 组件是否仍挂载：异步取回落定时复查，已卸载则不附着。 */
  isMounted: () => boolean;
  debugLog: TerminalEngineLogger;
}

/**
 * 终端引擎。一个实例 = 一块终端画面 + 其输入面；生命周期 open → … → dispose。
 * 对象身份即视图身份：checkpoint / replay / 视图归属等模块级 WeakMap 都以引擎实例为键。
 */
export interface TerminalEngine {
  readonly kind: TerminalEngineKind;
  readonly capabilities: Readonly<TerminalEngineCapabilities>;

  // ---- 几何 ----
  readonly cols: number;
  readonly rows: number;
  resize(cols: number, rows: number): void;
  /** 容器适配器（open 之后可用）。 */
  readonly fitter: TerminalFitter;
  /** 当前字号下的单元格 CSS 尺寸；渲染尚未就绪返回 null。 */
  getCellSize(): TerminalCellSize | null;
  /** 字体晚到后按已加载字体重量一次单元格；不支持返回 false。 */
  remeasureCellSize(): boolean;

  // ---- DOM ----
  /** 挂载到宿主（之后 element / textarea 才存在）。 */
  open(host: HTMLElement): void;
  /** 引擎根元素（open 前 undefined）。 */
  readonly element: HTMLElement | undefined;
  /** 键盘 / IME 输入面（隐藏 textarea）；open() 之前为 undefined。 */
  readonly textarea: HTMLTextAreaElement | undefined;
  focus(): void;

  // ---- 选项 ----
  /** 运行期选项：逐键赋值即生效（与重建无关）。 */
  readonly options: TerminalEngineOptions;
  /** 启用 Unicode 11 宽度表（unicode11=false 的引擎为 no-op）。 */
  enableUnicode11(): void;

  // ---- 输出 ----
  write(data: string | Uint8Array, callback?: () => void): void;
  writeln(data: string | Uint8Array, callback?: () => void): void;
  /** 整屏重绘 [start, end] 行（viewport 相对）。 */
  refresh(start: number, end: number): void;
  /** RIS：清空画面、scrollback 与模式。 */
  reset(): void;
  /** 清 scrollback，只留提示行。 */
  clear(): void;
  scrollToBottom(): void;
  scrollToLine(line: number): void;

  // ---- 输入 ----
  /** 用户输入（键盘 / IME 产出的已编码数据）。 */
  readonly onData: TerminalEngineEvent<string>;
  /** 以「用户键入」身份注入数据（等价于键盘产出）。 */
  input(data: string, wasUserInput?: boolean): void;
  /** 粘贴文本（按 bracketed paste 模式编码后走 onData）。 */
  paste(text: string): void;
  /** 键盘事件预处理：返回 false = 引擎不处理该键。 */
  attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean): void;

  // ---- 渲染 / 解析事件 ----
  readonly onRender: TerminalEngineEvent<{ start: number; end: number }>;
  /** 一批写入已被解析器消费（早于下一帧渲染）。 */
  readonly onWriteParsed: TerminalEngineEvent<void>;

  // ---- 缓冲读取 ----
  readonly buffer: TerminalBufferNamespace;

  // ---- 选区 ----
  getSelection(): string;
  clearSelection(): void;
  selectAll(): void;

  // ---- 解析钩子（capabilities.parserHooks） ----
  onCsi(id: TerminalCsiIdentifier, handler: TerminalCsiHandler): TerminalDisposable;
  onOsc(code: number, handler: TerminalOscHandler): TerminalDisposable;

  // ---- 链接（capabilities.linkProvider） ----
  registerLinkProvider(provider: TerminalLinkProvider): TerminalDisposable;

  // ---- 快照（capabilities.serialize） ----
  /** 全量 VT 快照（含 scrollback / 颜色 / 模式）；写回新实例即可还原画面。 */
  snapshot(): string;

  // ---- 渲染器 / 增强 ----
  /** 渲染器控制器；每个实例最多创建一次，由调用方在 dispose 之前释放。 */
  createRendererController(options: TerminalRendererControllerOptions): TerminalRendererController;
  /** 内联图片（capabilities.inlineImages）；失败吞掉记日志，不拖垮终端本体。 */
  attachInlineImages(options: TerminalInlineImageOptions): Promise<void>;

  /** 释放适配器与终端本体（渲染器控制器须先由调用方释放）。 */
  dispose(): void;
}
