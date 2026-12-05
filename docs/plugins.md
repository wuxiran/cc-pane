# 写 CC-Panes 界面插件

> 对应设计：docs/101 方案 A（受信插件，跑在主窗口）。接口参考了 [t3code-extensions](https://github.com/ZiHao256/t3code-extensions) 的 `host` 设计（MIT）。
> 手写示例：`src-tauri/resources/plugins/edge-glow/`（apiVersion 1，纯 JS）。
> 官方插件示例：`plugins/hello-view/`（apiVersion 2，TSX，经构建管线产出）。
> 宿主类型：`plugins/types/host.d.ts`。

**插件和 CC-Panes 主窗口同权**：它能调用主窗口能调的一切（开关会话、读写文件）。`permissions` 说明插件打算做什么，宿主据此控制几组接口能否访问（前端拦一次，data / media 的后端命令再按磁盘上的清单核一次），但这**不是沙盒**。只安装你信任的插件。

## 目录

```
my-plugin/
  plugin.json
  web.js          # ES 模块，导出 activate(host)
  styles.css      # 可选，启用时自动挂上、停用时移除
  assets/…        # 图片等，用 host.files.url() 取地址
```

安装：资源库 → 插件 → 「从文件夹安装」。安装时整个目录会复制到 `<数据目录>/plugins/<id>/`，复制时跳过 `.git`、`node_modules` 和符号链接，上限 500 个文件、20 MB。启用状态记在 `<数据目录>/plugins/state.json`。

随包插件：`src-tauri/resources/plugins/` 下的每个目录都会出现在插件页的「官方插件与示例」里，一键安装（复制到上面的插件目录）。已装插件的随包版本和已装版本不同时，插件行上出现「更新到 vX」。

## plugin.json

```json
{
  "id": "my-plugin",
  "apiVersion": 2,
  "name": "我的插件",
  "version": "1.0.0",
  "description": "…",
  "author": "…",
  "repository": "https://github.com/me/my-plugin",
  "locales": { "en": { "name": "My plugin", "description": "…" } },
  "permissions": ["ui", "data"],
  "entries": { "web": "web.js", "styles": ["styles.css"] }
}
```

| 字段 | 说明 |
|---|---|
| `id` | 小写字母、数字和 `-`，同时是安装目录名和数据目录名 |
| `apiVersion` | 用到的接口版本：`1` 或 `2`。比宿主支持的新时拒绝安装（当前宿主支持到 `2`，`1` 的插件照常运行） |
| `permissions` | 见下表。写了宿主不认识的权限会拒绝安装 |
| `locales` | 另一种界面语言（`en` / `zh`）下的名字和描述 |
| `entries.web` | ES 模块入口（`.js` / `.mjs`），可以用相对路径 `import` 同目录的其他文件 |

### 权限

插件页的卡片、安装确认框和「停用 → 启用」确认框都会用人话列出这些权限。

| 权限 | 插件页显示 | 管什么 |
|---|---|---|
| `ui` | 界面 | apiVersion 2 的挂载点（`activitybar.view`、`app.background`、`panes.overlay`）、`notify`、`app`、`backdrop`。v1 的 `app.overlay` / `statusbar.item` 不要求 |
| `sessions` | 会话状态 | `host.sessions` |
| `layout` | 窗格布局 | `host.layout`（窗格几何、编排连线、管道事件） |
| `data` | 本地数据 | `host.data`（后端也核对） |
| `llm` | 大模型 | `host.llm`（用用户在「供应商」里配置的 API Key，会产生费用） |
| `files` | 本地文件 | `host.files.pick`、`host.media`（后端也核对） |
| `workspaces` | 工作空间 | `host.workspaces`（新建、登记项目走后端核对） |
| `launch` | 启动会话 | `host.sessions.launch` |
| `fs` | 写文件 | `host.fs.writeTree`、`workspaces.create` 的 `files` / `dirs`（后端核对授权目录） |

## web.js

```js
export function activate(host) {
  const { h } = host;
  function Badge() {
    const { state, counts } = host.sessions.use();
    return state === "needsInput" ? h("span", null, host.t(`等你 ${counts.needsInput}`, `Waiting ${counts.needsInput}`)) : null;
  }
  host.register("statusbar.item", Badge);
  return () => { /* 可选：停用时调用 */ };
}
```

手写插件拿不到 `react` 包，要用 `host.React` / `host.h`（宿主的同一份 React，hooks 照常用）。用构建管线的官方插件可以直接 `import { useState } from "react"` 和写 JSX，见「官方插件构建」。文件通过 `ccplugin://` 协议加载，每次启用都重新拉取，改完代码后关掉再打开插件就能生效。

## host

签名以 `plugins/types/host.d.ts` 为准。

| 接口 | 说明 |
|---|---|
| `host.id`、`host.version`、`host.apiVersion` | 本插件 id、版本，宿主接口版本（`2`） |
| `host.React`、`host.h` | 宿主的 React 和 `createElement` |
| `host.register(slot, Component)` | 挂到挂载点，返回取消函数 |
| `host.register("activitybar.view", { id, icon, title: { zh, en }, component })` | 活动栏全屏视图（要 `ui`），见下 |
| `host.settings(Component)` | 插件设置面板，显示在插件页这一行的「设置」里 |
| `host.storage.get(key, fallback)` / `set` / `subscribe` / `use` | 小设置用的同步存储（localStorage，按插件隔离）。卸载时默认保留，勾选「同时删除插件保存的数据」才清掉；停用后 `set` 会抛错 |
| `host.style(css)` | 追加样式，返回移除函数，停用时自动移除 |
| `host.files.url(path)`、`host.files.text(path)` | 插件包里文件的地址 / 文本 |
| `host.files.pick({ title?, filters?, multiple?, directory? })` | 原生文件选择框，返回绝对路径数组，取消时为空（要 `files`） |
| `host.sessions.get()` / `subscribe(fn)` / `use()` | 会话状态快照（要 `sessions`），见下 |
| `host.layout.get()` / `subscribe(fn)` / `use()` | 窗格几何快照（要 `layout`），见下 |
| `host.layout.onPipeEvent(fn)` | 编排管道事件（要 `layout`），见下 |
| `host.data.get(key, fallback)` / `set(key, value)` / `delete(key)` / `list(prefix?)` / `subscribe(key, fn)` / `use(key, fallback)` | 持久 JSON 文档（要 `data`），见下。除 `use` / `subscribe` 外都返回 Promise |
| `host.media.import(path)` → `{ name, url }`、`url(name)`、`urlAsync(name)`、`remove(name)`、`list()` | 导入的媒体（要 `files`），见下 |
| `host.llm.complete({ prompt, system?, maxTokens?, providerId?, modelId? })` → `Promise<string>` | 一次性大模型补全（要 `llm`），出错抛 `Error`（消息里带 HTTP 状态和响应开头） |
| `host.llm.providers()` | 能直连补全的供应商 `[{ id, name, defaultModelId, models: [{ id, label }] }]`，给插件做「选模型」下拉 |
| `host.workspaces.list()` / `current()` / `use()` / `subscribe(fn)` | 工作空间列表（要 `workspaces`）：`{ id, name, alias, path, projects: [{ id, name, path }] }`；`use()` 返回 `{ workspaces, currentId }` |
| `host.workspaces.create({ name, path?, files?, dirs? })` | 新建工作空间（要 `workspaces`；带 `files` / `dirs` 还要 `fs`），返回 `{ workspace, scaffold }`，见下 |
| `host.workspaces.addProject(workspace, path)` | 把目录登记为项目（`workspace` 是 id 或名字，已登记时返回原项目） |
| `host.sessions.launch({ cli, cwd, workspaceId?, prompt?, appendSystemPrompt? })` | 在新标签里启动 CLI（要 `launch`），见下 |
| `host.fs.writeTree(targetDir, files, { dirs? })` | 往授权目录铺文件（要 `fs`），见下 |
| `host.appearance.get()` / `use()` / `subscribe(fn)` | `{ isDark, reducedMotion, animationIntensity, themeId }`（要 `ui`）；`animationIntensity` 只由系统「减少动态效果」决定：`reducedMotion ? "reduced" : "full"`（宿主没有全局动效设置，插件要细调请自带设置项；`"off"` 仅为类型兼容保留） |
| `host.app.windowFocused()` / `useWindowFocused()` / `onWindowFocusChange(fn)` | 窗口有焦点且没被隐藏（要 `ui`） |
| `host.app.windowVisible()` / `useWindowVisible()` | 窗口没被隐藏（最小化 / 切到别的桌面），不管焦点（要 `ui`） |
| `host.backdrop.covered()` / `useCovered()` | 背景是否被浅色终端垫层完全挡住（要 `ui`），见下 |
| `host.notify(message, kind?)` | 底部提示，`kind` 为 `info`（默认）/ `success` / `warning` / `error`（要 `ui`） |
| `host.app.viewMode()` / `useViewMode()` | 主区当前视图：`"panes"`、`"home"`、`"plugin:<id>:<view>"` 等（要 `ui`）。背景层可据此在看不见时暂停视频 |
| `host.app.openView(viewId)` / `closeView()` | 切到本插件的全屏视图 / 回到分屏（要 `ui`） |
| `host.backdrop.set({ glassBlur?, terminalOpacity? } \| null)` | 让分屏面板半透明、透出 `app.background`（与内置壁纸同一套处理：装饰光斑隐藏；`glassBlur` 0–40px，默认 8；`terminalOpacity` 终端底色浓度 0–1，默认 1 即终端不透明，内置静态壁纸生效时以壁纸设置为准）；`null` 恢复，停用时自动恢复（要 `ui`） |
| `host.lang()`、`host.useLang()`、`host.t(中文, 英文)` | 界面语言（`"zh"` / `"en"`）；组件里先调一次 `useLang()`，切换语言时会重绘 |
| `host.onDispose(fn)` | 停用时调用 |

### 挂载点

| slot | 位置 | 说明 |
|---|---|---|
| `app.overlay` | 盖住整个主窗口的浮层 | 容器 `pointer-events: none`，需要点击的元素自己设 `pointer-events: auto` |
| `statusbar.item` | 状态栏左侧，保持唤醒指示后面 | 放短小的文字或图标 |
| `app.background` | 分屏区最底层，和内置壁纸同层，在窗格内容之下 | 要 `ui`。`pointer-events: none`、`aria-hidden`。默认面板不透明会盖住它，调 `host.backdrop.set()` 让面板半透明。只在分屏视图里可见 |
| `panes.overlay` | 盖在分屏区上方（窗格之上、主区之内） | 要 `ui`。`pointer-events: none`，容器左上角就是 `host.layout` 的坐标原点，用来画粒子、管道、高亮框 |
| `activitybar.view` | 活动栏图标 + 主区全屏页 | 要 `ui`。见下 |

组件不接收 props，数据从 `host.*` 接口拿。

### 活动栏全屏视图

```ts
host.register("activitybar.view", {
  id: "main",                                // 小写字母、数字、-，最长 32
  icon: "Clapperboard",                      // lucide 图标名或 "<svg …>" 字符串
  title: { zh: "短剧制作台", en: "Drama studio" },
  component: Studio,
});
```

- 活动栏多一个图标，点击把主区切到 `plugin:<插件 id>:<视图 id>`，再点一次回到分屏。和内置全屏页一样 keep-alive：首次打开时挂载，之后切走只隐藏不卸载。
- 停用、卸载插件或组件出错时，图标消失；正停在这个视图上会退回分屏。
- 这个视图会被记住，下次启动回到它；启动时插件没加载出这个视图（被停用、删了、出错）也退回分屏。
- 图标名可以写 PascalCase 或 kebab-case，可用的：`AudioLines` `BookOpen` `Bot` `Brush` `Camera` `Clapperboard` `Compass` `FileText` `Film` `FlaskConical` `Gamepad2` `Gauge` `Globe` `Image` `LayoutDashboard` `Library` `Lightbulb` `ListTodo` `Map` `MessageSquare` `Music` `NotebookPen` `Palette` `PenTool` `Puzzle` `Rocket` `Sparkles` `Star` `Terminal` `Video` `Wallpaper` `Wand2` `Zap`（新增见 `web/plugins/PluginViews.tsx`）。不认识的名字显示拼图图标。`<svg>` 用 `currentColor` 就能跟随主题。

### 会话快照

```ts
{
  state: "idle" | "running" | "needsInput" | "ready" | "blocked", // 最急的那个
  counts: { idle, running, needsInput, ready, blocked },
  sessions: [{ sessionId, status, state, tabId, title, projectPath }]
}
```

`needsInput` 表示在等你回答或审批，`blocked` 表示出错，`ready` 表示在后台跑完、你还没看。`status` 是原始终端状态，例如 `thinking`、`toolRunning`、`waitingInput`。已退出的会话不在列表里。

### 窗格几何（host.layout）

```ts
{
  visible: boolean,                 // 主区在分屏视图
  container: { x, y, width, height },  // 分屏区在窗口里的位置（视口坐标）
  panes: [{
    paneId, tabId, sessionId, title, parentTabId,
    rect: { x, y, width, height },  // 相对 container 左上角（= panes.overlay 容器左上角）
    focused: boolean,
    status: string                  // 原始终端状态，没有会话为 "none"
  }],
  edges: [{ fromPaneId, toPaneId }] // 编排派发的父子连线（master → worker）
}
```

数据源：当前布局的面板树、终端状态、编排绑定；位置量 DOM，有订阅时才盯尺寸变化（ResizeObserver + 窗口缩放 + store 变化），每帧最多量一次，没变就不通知。

`host.layout.onPipeEvent(fn)`：编排的 master → worker 数据流事件，载荷即宿主监听的 `orchestration-pipe-event`（`{ eventId, correlationId, sequence, kind: "dispatch" | "message" | "report", phase: "queued" | "flowing" | "delivered" | "failed", fromBinding?, toBinding?, fromSession?, toSession?, summary, reason?, createdAt, … }`），另外带上两端所在窗格 `fromPaneId` / `toPaneId`（找不到为 `null`）。

### 数据（host.data）

- 位置：`<数据目录>/plugin-data/<插件 id>/<key>.json`，一份文档一个文件。开发版用开发数据目录（和 `plugins/` 同级）。
- `key`：字母或数字开头，只含字母、数字、`.`、`_`、`-`，最长 128（不能有 `/`）。命名空间用前缀：`project.<id>`，再 `list("project.")`。
- 单个文档序列化后上限 16 MB；写入是原子的（先写临时文件再改名）。文件损坏时 `get` 抛错，不当成空。
- `use(key, fallback)` 是 React hook：先返回 `fallback`，读到后重绘；本插件 `set` / `delete` 之后立即反映。
- 卸载插件默认**保留**数据，重装后接着用；插件页卸载框里勾选「同时删除插件保存的数据」才删（命令 `plugin_uninstall { id, purgeData: true }`）。

### 媒体（host.media）

- `import(path)`：把 `files.pick` 选到的文件复制进 `plugin-data/<id>/media/`，文件名规整成安全的名字，重名加 `-1`、`-2`…；单个上限 2 GB。返回 `{ name, url }`，配置里存 `name`，用时再 `url(name)`。
- `url(name)` 返回能直接给 `<video>` / `<audio>` / `<img>` 的地址：和内置壁纸视频同一条路（Tauri asset 协议），支持 Range 请求，视频能拖进度。激活前宿主已预取媒体目录，所以 `url` 是同步的；万一还没就绪会抛错，可以改用 `await urlAsync(name)`。
- 视频背景请遵守 docs/39 的约束：原生 `<video muted playsInline loop>`，不要用 canvas / WebGL 画视频帧；看不见时暂停：`host.app.useViewMode()` 不是分屏、`host.app.useWindowVisible()` 为 false、`host.app.useWindowFocused()` 为 false（按用户设置）、`host.backdrop.useCovered()` 为 true。

### 背景被挡住（host.backdrop.useCovered）

插件调了 `host.backdrop.set()`、当前是浅色主题且当前布局里有终端时，分屏区会垫一层不透明面板色，背景完全看不见——这是内置壁纸暂停视频的同一条判断（`MainViewSwitcher` 的 `terminalSolidUnderlay`）。`useCovered()` 为 true 时请暂停视频，变回 false 再继续。

### 工作空间、启动会话、写文件

这三组够把「资料空间」这类「建目录 + 铺模板 + 登记工作空间 + 拉起助手会话」的功能做成插件：

```ts
const [dir] = await host.files.pick({ directory: true, title: "选资料空间目录" }); // 选中的目录成为 fs 授权目录
const { workspace } = await host.workspaces.create({
  name: "资料空间",
  path: dir ?? "~/CC-Panes-Library",          // 不选就用主目录下的默认位置
  files: TEMPLATE,                             // [{ path: ".claude/skills/ingest/SKILL.md", content, executable? }]
  dirs: ["inbox", "uploads", "works", ".trash"],
});
const project = await host.workspaces.addProject(workspace.id, workspace.path!);
host.sessions.launch({ cli: "claude", cwd: project.path, workspaceId: workspace.id, appendSystemPrompt: "…" });
```

- `workspaces.create`：同名工作空间已存在时抛错（先用 `list()` 找）。带 `path` 时这个目录成为本插件的 `fs` 授权目录；带 `files` / `dirs` 时**先**铺文件、**再**登记工作空间——登记时宿主只在缺 `CLAUDE.md` 时写通用模板，这样留下的是插件自己的模板。
- `fs.writeTree`：只能写进 ① 用户在本插件弹出的 `files.pick({ directory: true })` 里选的文件夹，② 本插件 `workspaces.create({ path })` 的目录，及它们的子目录。授权由后端记录（前端传路径没用），只在本次运行内有效，停用 / 卸载插件即清掉。从不覆盖已有文件（返回 `kept`），不跟随符号链接，文件路径只允许普通段（不能 `..`、不能绝对路径），一次最多 200 个文件、共 10 MB。`executable: true` 在 macOS / Linux 上设为 0755。
- `sessions.launch`：`cwd` 是 `workspaceId` 那个工作空间的某个项目时，按该项目的启动配置（环境、运行配置、SSH / WSL）启动，和新标签页 / 空态启动按钮同一条解析链；否则在 `cwd` 开一个普通的 `cli` 标签。会先切回分屏。`prompt` 是首条输入，`appendSystemPrompt` 追加系统提示。

### 大模型（host.llm）

走用户在「供应商」里已保存的供应商：Anthropic Messages 协议（anthropic / proxy / kimi 类型）或 OpenAI 兼容的 chat/completions，直接从主窗口发请求，密钥只在这一次调用里从系统凭据库取出。

- 不传 `providerId`：用第一个存了 API Key、能直连的供应商（与原内置短剧制作台的选法相同）。
- 不传 `modelId`：用该供应商的默认模型，再不行用它的第一个模型。
- `maxTokens` 默认 2048；`system` 为空时不发。

## 官方插件构建

官方插件源码放仓库顶层 `plugins/`：

```
plugins/
  types/host.d.ts          # 宿主类型
  tsconfig.json
  <id>/
    plugin.json            # entries.web 必须是 "web.js"；有样式时 entries.styles 写 ["styles.css"]
    src/index.tsx          # export function activate(host: PluginHost)
    src/*.css              # 在源码里 import，合成一个 styles.css
    public/…               # 可选，原样复制到输出目录（用 host.files.url() 取）
```

`npm run build:plugins`（先 `tsc -p plugins/tsconfig.json` 检查类型，再 `node scripts/build-plugins.mjs [id…]`）把每个插件用 vite 库模式构建成 `src-tauri/resources/plugins/<id>/web.js`（ES 模块），并复制 `plugin.json`、样式和 `public/`。

- **React 不打包**：构建时 `react`、`react/jsx-runtime`、`react-dom` 被换成小垫片，从宿主在加载插件前设好的全局 `globalThis.__CCPANES_PLUGIN_RUNTIME__ = { React, jsxRuntime, ReactDOM }` 取，插件和主窗口共用同一份 React，hooks、Context、`createPortal` 都正常。所以源码里照常 `import { useState } from "react"`、写 JSX（automatic runtime）。别的 npm 依赖会打进 `web.js`。
- `npm run build`（也就是 tauri 的 `beforeBuildCommand`）最后会跑 `build:plugins`，发布包里带着全部官方插件；`npm run tauri:dev` 启动前也会先构建一次。
- 构建产物不进 git（`.gitignore`），输出目录里有 `.generated-by-build-plugins` 标记；脚本拒绝覆盖不是它生成的目录（例如手写的 `edge-glow`）。
- 改完插件：`npm run build:plugins` → 插件页点「更新到 vX」（版本号变了时）或重新安装；也可以直接用「从文件夹安装」装 `src-tauri/resources/plugins/<id>/`。

## 官方插件 UI 小套件（@ccpanes/ui）

`plugins/_shared/ui.tsx` 是给官方插件共用的一小组组件，**不是宿主接口**：构建时打进每个用到它的插件（JS 进 `web.js`，样式进 `styles.css`），所以用了它的插件 `plugin.json` 必须写 `"styles": ["styles.css"]`（漏了构建会报错）。样式全部取宿主主题变量，深浅色和自定义主题自动跟随，类名统一 `ccpui-` 前缀。

```tsx
import { Button, Input, Textarea, Select, Field, Modal, Tooltip, Tabs, EmptyState, Spinner } from "@ccpanes/ui";
```

| 组件 | 说明 |
|---|---|
| `Button` | `variant`: `primary` / `secondary`（默认）/ `ghost` / `danger`；`size`: `sm` / `md`；`loading` 时转圈并禁用；默认 `type="button"` |
| `Input`、`Textarea` | 原生控件换外观，其余属性照传 |
| `Select` | 原生 `<select>`：`value`、`options: [{ value, label, disabled? }]`、`onChange(value)`、`placeholder?` |
| `Field` | 表单行：`label` + 控件 + `hint` |
| `Modal` | `open`、`onClose`、`title`、`description?`、`footer?`、`width?`（默认 440）、`dismissible?`；挂到 body，Esc / 点遮罩关闭，打开时焦点移进去、关闭后还回去 |
| `Tooltip` | `content`、`side?`；纯 CSS 悬停提示 |
| `Tabs` | 标签页头：`value`、`items: [{ value, label }]`、`onChange`；←/→ 切换。内容由调用方按 `value` 渲染 |
| `EmptyState` | `icon?`、`title`、`description?`、`action?` |
| `Spinner` | 转圈，`label?` 给读屏 |

要新增组件就改 `plugins/_shared/`，所有官方插件重新构建后生效；`_` 开头的目录不会被当成插件构建。

## 从内置功能迁来的数据

短剧制作台改成 `drama-studio` 插件：启动时如果旧的 `drama_projects / drama_episodes / drama_shots` 表里有数据、而 `plugin-data/drama-studio/legacy-import.json` 还不存在，就把三张表原样导出成这个文件（`{ projects, episodes, shots, exportedAt, source }`，每行带全部列，列名是数据库的 snake_case）。插件首次运行时用 `host.data.get("legacy-import")` 读取导入，导入后自己记个标记即可。导出只做一次、从不删表（`cc_panes_core::services::plugin_legacy_drama`）。

动态壁纸改成 `live-wallpaper` 插件：启动时如果 `config.toml` 的 `[wallpaper]` 配了视频（`kind = "video"` 且有 `file`）或音乐（`music.file`），而 `plugin-data/live-wallpaper/legacy-import.json` 还不存在，就把设置里引用的文件（主文件、音乐文件）从 `<数据目录>/wallpapers/` **复制**到 `plugin-data/live-wallpaper/media/`（文件名不变），再写 `legacy-import.json`：

```json
{
  "settings": { "enabled": true, "kind": "video", "file": "….mp4", "fit": "cover", "opacity": 1, "blur": 0, "dim": 0.2,
                "terminalOpacity": 0.85, "glassBlur": 8,
                "video": { "autoplay": true, "playbackRate": 1, "pauseWhenUnfocused": true, "powerSaver": "auto" },
                "music": { "enabled": true, "file": "….mp3", "volume": 0.5, "loopPlayback": true, "autoplay": true,
                           "pauseWhenUnfocused": false, "useVideoAudio": false } },
  "media": { "file": "….mp4", "musicFile": "….mp3" },
  "missing": [],
  "exportedAt": "…", "source": "config.toml [wallpaper]"
}
```

`settings` 是 `[wallpaper]` 整段原样（camelCase 键，缺省的键不会补）；`media` 里是复制好的媒体名，直接 `host.media.url(name)`；设置引用了但找不到的文件列在 `missing`、对应 `media` 字段为 `null`。只复制不删除原文件和原设置，工作空间级的壁纸覆盖不在交接范围内（`cc_panes_core::services::plugin_legacy_wallpaper`）。

## 出错时

- 清单有问题，或接口版本太新：插件行显示「无法加载」和原因，插件不会运行。
- `activate` 抛错，或插件组件渲染出错：这个插件会被停掉（它的挂载点、活动栏视图、半透明请求一起撤掉），行上显示「出错已停止」和原因，点「重新加载」可以再试。主界面不受影响。
- 每次激活成功或失败都会写进 CC-Panes 日志（`[plugin] …`）。

## 样式

颜色请用 CC-Panes 的主题变量（`var(--app-text-primary)`、`var(--app-border)`、`var(--app-status-warning)` 等），深浅色由它们处理。类名加上自己的前缀，避免撞到宿主的样式。
