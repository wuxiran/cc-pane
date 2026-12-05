// CC-Panes 界面插件的宿主接口（apiVersion 2，兼容 1）。官方插件用：
//   import type { PluginHost } from "../../types/host";
//   export function activate(host: PluginHost) { … }
// 与 web/plugins/pluginHost.ts 的 host 对象一一对应；改宿主时同步这里和 docs/plugins.md。
import type * as ReactNS from "react";
import type { ComponentType } from "react";

export type PluginLang = "zh" | "en";
export type PluginPermission = "ui" | "sessions" | "layout" | "data" | "llm" | "files" | "workspaces" | "launch" | "fs";
export type PluginSlotName = "app.overlay" | "statusbar.item" | "app.background" | "panes.overlay";
export type Unsubscribe = () => void;

export interface PluginViewSpec {
  /** 插件内唯一：小写字母、数字、-，最长 32。 */
  id: string;
  /** lucide 图标名（如 "Clapperboard"、"book-open"，可用列表见 docs/plugins.md）或 `<svg …>` 字符串。 */
  icon: string;
  title: { zh: string; en: string };
  component: ComponentType<object>;
}

export type PluginSessionState = "idle" | "running" | "needsInput" | "ready" | "blocked";

export interface PluginSessionView {
  sessionId: string;
  status: string;
  state: PluginSessionState;
  tabId: string | null;
  title: string | null;
  projectPath: string | null;
}

export interface PluginSessionsSnapshot {
  state: PluginSessionState;
  counts: Record<PluginSessionState, number>;
  sessions: PluginSessionView[];
}

export interface PluginRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PluginLayoutPane {
  paneId: string;
  tabId: string | null;
  sessionId: string | null;
  title: string | null;
  parentTabId: string | null;
  /** 相对 container 左上角（= panes.overlay 容器左上角）。 */
  rect: PluginRect;
  focused: boolean;
  /** 原始终端状态（thinking / toolRunning / waitingInput / error …），无会话为 "none"。 */
  status: string;
}

export interface PluginLayoutSnapshot {
  /** 分屏区是否正在显示（主区在分屏视图）。 */
  visible: boolean;
  /** 分屏区在窗口里的位置（视口坐标）。 */
  container: PluginRect;
  panes: PluginLayoutPane[];
  /** 编排派发的父子连线（master → worker）。 */
  edges: Array<{ fromPaneId: string; toPaneId: string }>;
}

/** 编排管道事件 `orchestration-pipe-event` 的载荷，外加两端所在窗格。 */
export interface PluginPipeEvent {
  schemaVersion: number;
  eventId: string;
  correlationId: string;
  attempt?: number;
  sequence: number;
  workspaceId: string;
  kind: "dispatch" | "message" | "report";
  phase: "queued" | "flowing" | "delivered" | "failed";
  fromBinding?: string;
  toBinding?: string;
  fromSession?: string;
  toSession?: string;
  summary: string;
  reason?: string;
  createdAt: string;
  fromPaneId: string | null;
  toPaneId: string | null;
}

export interface LlmProviderInfo {
  id: string;
  name: string;
  defaultModelId: string | null;
  models: Array<{ id: string; label: string }>;
}

export interface LlmCompleteRequest {
  prompt: string;
  system?: string;
  /** 默认 2048。 */
  maxTokens?: number;
  /** 不填：第一个能直连的供应商。 */
  providerId?: string;
  /** 不填：供应商默认模型，再不行第一个模型。 */
  modelId?: string;
}

export interface FilePickOptions {
  title?: string;
  filters?: Array<{ name: string; extensions: string[] }>;
  multiple?: boolean;
  directory?: boolean;
}

export type NotifyKind = "info" | "success" | "warning" | "error";

export interface PluginWorkspaceProject {
  id: string;
  /** 别名，没有时取目录名。 */
  name: string;
  path: string;
}

export interface PluginWorkspace {
  id: string;
  /** 工作空间名（唯一）。 */
  name: string;
  alias: string | null;
  path: string | null;
  projects: PluginWorkspaceProject[];
}

export interface PluginWorkspacesSnapshot {
  workspaces: PluginWorkspace[];
  /** 侧栏当前展开的工作空间 id。 */
  currentId: string | null;
}

export interface PluginTreeFile {
  /** 相对目标目录，只允许普通路径段（`a/b.md`）。 */
  path: string;
  content: string;
  /** Unix 上设成可执行（脚本）。 */
  executable?: boolean;
}

export interface PluginTreeReport {
  root: string;
  /** 新写的文件。 */
  written: string[];
  /** 已存在、保留原样的文件。 */
  kept: string[];
}

export interface CreateWorkspaceRequest {
  name: string;
  /** 工作空间目录，可 `~/` 开头。给了就成为本插件的 fs 授权目录。 */
  path?: string;
  /** 登记工作空间之前铺进 path 的文件（要 `fs`），不覆盖已有文件。 */
  files?: PluginTreeFile[];
  /** 要建的空目录（相对 path，要 `fs`）。 */
  dirs?: string[];
}

export interface LaunchRequest {
  /** "claude" | "codex" | "gemini" | "opencode" | … ；"none" 为普通 shell。 */
  cli: string;
  /** 工作目录（绝对路径）。 */
  cwd: string;
  /** 工作空间 id 或名字。cwd 是它的项目时按该项目的启动配置启动（同新标签页）。 */
  workspaceId?: string;
  /** 首条输入（只在首次启动时注入）。 */
  prompt?: string;
  /** 追加系统提示。 */
  appendSystemPrompt?: string;
}

export interface PluginAppearance {
  isDark: boolean;
  /** 系统「减少动态效果」。 */
  reducedMotion: boolean;
  /**
   * 动效强度：只由系统「减少动态效果」决定（reducedMotion ? "reduced" : "full"）。
   * 宿主没有全局动效设置，插件要细调请自带设置项；"off" 仅为兼容保留，宿主不会给出。
   */
  animationIntensity: "off" | "reduced" | "full";
  /** 当前主题 id。 */
  themeId: string;
}

export interface PluginHost {
  readonly id: string;
  readonly version: string;
  /** 宿主支持的接口版本（当前 2）。 */
  readonly apiVersion: number;
  readonly React: typeof ReactNS;
  readonly h: typeof ReactNS.createElement;
  /** 构建管线把 `react/jsx-runtime` 映射到这里，手写插件用不到。 */
  readonly jsxRuntime: unknown;

  register(slot: PluginSlotName, component: ComponentType<object>): Unsubscribe;
  /** 活动栏全屏视图（要 `ui`）。 */
  register(slot: "activitybar.view", view: PluginViewSpec): Unsubscribe;
  /** 插件设置面板（插件页这一行的「设置」）。 */
  settings(component: ComponentType<object>): Unsubscribe;

  /** 小设置用：localStorage，同步。大数据用 `data`。 */
  storage: {
    get<T = unknown>(key: string, fallback?: T): T;
    set(key: string, value: unknown): void;
    subscribe(key: string, fn: () => void): Unsubscribe;
    use<T = unknown>(key: string, fallback?: T): T;
  };

  style(css: string): Unsubscribe;

  files: {
    /** 插件包里文件的地址。 */
    url(path: string): string;
    text(path: string): Promise<string>;
    /** 原生文件选择框，返回绝对路径；取消为空数组（要 `files`）。选文件夹时它成为本插件的 fs 授权目录。 */
    pick(options?: FilePickOptions): Promise<string[]>;
  };

  /** 会话状态（要 `sessions`）；launch 要 `launch`。 */
  sessions: {
    get(): PluginSessionsSnapshot;
    subscribe(fn: (snapshot: PluginSessionsSnapshot) => void): Unsubscribe;
    use(): PluginSessionsSnapshot;
    /** 在新标签里启动 CLI（切回分屏），和新标签页的启动按钮同一条路。参数不对时同步抛错。 */
    launch(request: LaunchRequest): void;
  };

  /** 工作空间（要 `workspaces`）。 */
  workspaces: {
    list(): PluginWorkspace[];
    current(): PluginWorkspace | null;
    use(): PluginWorkspacesSnapshot;
    subscribe(fn: (snapshot: PluginWorkspacesSnapshot) => void): Unsubscribe;
    /** 新建；同名已存在时抛错。 */
    create(request: CreateWorkspaceRequest): Promise<{ workspace: PluginWorkspace; scaffold: PluginTreeReport | null }>;
    /** 把目录登记为项目（已登记时返回原项目）。workspace 是 id 或名字。 */
    addProject(workspace: string, path: string): Promise<PluginWorkspaceProject>;
  };

  /**
   * 写文件（要 `fs`）：只能写进用户在本插件的 `files.pick({ directory: true })` 里选的文件夹，
   * 或本插件 `workspaces.create({ path })` 新建的工作空间目录（及其子目录），后端核对；授权只在本次运行内有效。
   * 从不覆盖已有文件，不跟随符号链接，一次最多 200 个文件、共 10 MB。
   */
  fs: {
    writeTree(targetDir: string, files: PluginTreeFile[], options?: { dirs?: string[] }): Promise<PluginTreeReport>;
  };

  /** 外观（要 `ui`）。 */
  appearance: {
    get(): PluginAppearance;
    use(): PluginAppearance;
    subscribe(fn: (appearance: PluginAppearance) => void): Unsubscribe;
  };

  /** 窗格几何与编排管道事件（要 `layout`）。 */
  layout: {
    get(): PluginLayoutSnapshot;
    subscribe(fn: (snapshot: PluginLayoutSnapshot) => void): Unsubscribe;
    use(): PluginLayoutSnapshot;
    onPipeEvent(fn: (event: PluginPipeEvent) => void): Unsubscribe;
  };

  /**
   * 持久 JSON 文档（要 `data`）：`<数据目录>/plugin-data/<id>/<key>.json`，单个 ≤ 16 MB。
   * key：字母或数字开头，只含字母、数字、. _ -，最长 128。
   */
  data: {
    get<T = unknown>(key: string, fallback?: T): Promise<T>;
    set(key: string, value: unknown): Promise<void>;
    delete(key: string): Promise<boolean>;
    /** 按字典序列出键，可按前缀过滤。 */
    list(prefix?: string): Promise<string[]>;
    subscribe(key: string, fn: () => void): Unsubscribe;
    /** React hook：先返回 fallback，读到后重绘；set 之后立即反映。 */
    use<T = unknown>(key: string, fallback?: T): T;
  };

  /** 导入的媒体（要 `files`）：`plugin-data/<id>/media/`，地址支持 Range（视频可拖进度）。 */
  media: {
    import(path: string): Promise<{ name: string; url: string }>;
    url(name: string): string;
    urlAsync(name: string): Promise<string>;
    remove(name: string): Promise<boolean>;
    list(): Promise<string[]>;
  };

  /** 一次性大模型补全，走用户在「供应商」里配置的 API Key（要 `llm`）。出错时抛 Error。 */
  llm: {
    providers(): Promise<LlmProviderInfo[]>;
    complete(request: LlmCompleteRequest): Promise<string>;
  };

  /** 底部提示消息（要 `ui`）。 */
  notify(message: string, kind?: NotifyKind): void;

  /** 主区视图（要 `ui`）。 */
  app: {
    viewMode(): string;
    useViewMode(): string;
    openView(viewId: string): void;
    closeView(): void;
    /** 窗口有焦点且没被隐藏。 */
    windowFocused(): boolean;
    useWindowFocused(): boolean;
    onWindowFocusChange(fn: (focused: boolean) => void): Unsubscribe;
    /** 窗口没被隐藏（最小化 / 切到别的桌面），不管焦点。 */
    windowVisible(): boolean;
    useWindowVisible(): boolean;
  };

  /**
   * 让分屏面板半透明、透出 app.background（要 `ui`）；null 恢复。停用时自动恢复。
   * 生效时同内置壁纸：装饰光斑隐藏；`glassBlur` 面板磨砂 0–40px（默认 8）；
   * `terminalOpacity` 终端底色浓度 0–1（默认 1 = 终端不透明），内置静态壁纸生效时以壁纸的为准。
   */
  backdrop: {
    set(backdrop: { glassBlur?: number; terminalOpacity?: number } | null): void;
    /** 背景是否被亮色终端垫层完全挡住（同内置壁纸暂停视频的判断）；挡住时请暂停视频。 */
    covered(): boolean;
    useCovered(): boolean;
  };

  lang(): PluginLang;
  useLang(): PluginLang;
  t(zh: string, en: string): string;
  onDispose(fn: () => void): Unsubscribe;
}

/** 插件入口：`export function activate(host)`，可返回停用时调用的清理函数。 */
export type ActivatePlugin = (host: PluginHost) => void | (() => void) | Promise<void | (() => void)>;
