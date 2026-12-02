# 写 CC-Panes 界面插件

> 对应设计：docs/101 方案 A（受信插件，跑在主窗口）。接口参考了 [t3code-extensions](https://github.com/ZiHao256/t3code-extensions) 的 `host` 设计（MIT）。
> 示例：`src-tauri/resources/plugins/edge-glow/`（资源库 → 插件 → 示例插件 里一键安装）。

**插件和 CC-Panes 主窗口同权**：它能调用主窗口能调的一切（开关会话、读写文件）。`permissions` 只说明插件打算做什么，宿主用它来控制几组接口能否访问，但这**不是沙盒**。只安装你信任的插件。

## 目录

```
my-plugin/
  plugin.json
  web.js          # ES 模块，导出 activate(host)
  styles.css      # 可选，启用时自动挂上、停用时移除
  assets/…        # 图片等，用 host.files.url() 取地址
```

安装：资源库 → 插件 → 「从文件夹安装」。安装时整个目录会复制到 `<数据目录>/plugins/<id>/`，复制时跳过 `.git`、`node_modules` 和符号链接，上限 500 个文件、20 MB。启用状态记在 `<数据目录>/plugins/state.json`。

## plugin.json

```json
{
  "id": "my-plugin",
  "apiVersion": 1,
  "name": "我的插件",
  "version": "1.0.0",
  "description": "…",
  "author": "…",
  "repository": "https://github.com/me/my-plugin",
  "locales": { "en": { "name": "My plugin", "description": "…" } },
  "permissions": ["ui", "sessions"],
  "entries": { "web": "web.js", "styles": ["styles.css"] }
}
```

| 字段 | 说明 |
|---|---|
| `id` | 小写字母、数字和 `-`，同时是安装目录名 |
| `apiVersion` | 用到的接口版本。比宿主支持的新时拒绝安装（当前宿主支持到 `1`） |
| `permissions` | `ui`：挂界面；`sessions`：读会话状态。写了宿主不认识的权限会拒绝安装 |
| `locales` | 另一种界面语言（`en` / `zh`）下的名字和描述 |
| `entries.web` | ES 模块入口（`.js` / `.mjs`），可以用相对路径 `import` 同目录的其他文件 |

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

插件拿不到 `react` 包，要用 `host.React` / `host.h`（宿主的同一份 React，hooks 照常用）。文件通过 `ccplugin://` 协议加载，每次启用都重新拉取，改完代码后关掉再打开插件就能生效。

## host

| 接口 | 说明 |
|---|---|
| `host.id`、`host.version`、`host.apiVersion` | 本插件 id、版本，宿主接口版本 |
| `host.React`、`host.h` | 宿主的 React 和 `createElement` |
| `host.register(slot, Component)` | 挂到挂载点，返回取消函数 |
| `host.settings(Component)` | 插件设置面板，显示在插件页这一行的「设置」里 |
| `host.storage.get(key, fallback)` / `set(key, value)` / `subscribe(key, fn)` / `use(key, fallback)` | 插件自己的持久化存储（JSON，按插件隔离），`use` 是 React hook。卸载时清空；停用后 `set` 会抛错 |
| `host.style(css)` | 追加样式，返回移除函数，停用时自动移除 |
| `host.files.url(path)`、`host.files.text(path)` | 插件包里文件的地址 / 文本 |
| `host.sessions.get()` / `subscribe(fn)` / `use()` | 会话状态快照（要 `sessions` 权限），见下 |
| `host.lang()`、`host.useLang()`、`host.t(中文, 英文)` | 界面语言（`"zh"` / `"en"`）；组件里先调一次 `useLang()`，切换语言时会重绘 |
| `host.onDispose(fn)` | 停用时调用 |

### 挂载点

| slot | 位置 | 说明 |
|---|---|---|
| `app.overlay` | 盖住整个主窗口的浮层 | 容器设置了 `pointer-events: none`，需要点击的元素自己设 `pointer-events: auto` |
| `statusbar.item` | 状态栏左侧，保持唤醒指示后面 | 放短小的文字或图标 |

组件不接收 props，数据从 `host.sessions` 等接口拿。

### 会话快照

```ts
{
  state: "idle" | "running" | "needsInput" | "ready" | "blocked", // 最急的那个
  counts: { idle, running, needsInput, ready, blocked },
  sessions: [{ sessionId, status, state, tabId, title, projectPath }]
}
```

`needsInput` 表示在等你回答或审批，`blocked` 表示出错，`ready` 表示在后台跑完、你还没看。`status` 是原始终端状态，例如 `thinking`、`toolRunning`、`waitingInput`。已退出的会话不在列表里。

## 出错时

- 清单有问题，或接口版本太新：插件行显示「无法加载」和原因，插件不会运行。
- `activate` 抛错，或插件组件渲染出错：这个插件会被停掉，行上显示「出错已停止」和原因，点「重新加载」可以再试。主界面不受影响。
- 每次激活成功或失败都会写进 CC-Panes 日志（`[plugin] …`）。

## 样式

颜色请用 CC-Panes 的主题变量（`var(--app-text-primary)`、`var(--app-border)`、`var(--app-status-warning)` 等），深浅色由它们处理。类名加上自己的前缀，避免撞到宿主的样式。
