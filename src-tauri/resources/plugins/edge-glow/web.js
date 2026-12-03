// 边缘光：CC-Panes 界面插件示例（写法见 docs/plugins.md）。
// 有会话等你回答 / 出错 / 在后台跑完时，窗口边缘亮起对应颜色的光；状态栏放一个小圆点。

const COLORS = {
  needsInput: "var(--app-status-warning)",
  blocked: "var(--app-status-danger)",
  ready: "var(--app-status-success)",
  running: "var(--app-accent)",
};

const DEFAULTS = { needsInput: true, blocked: true, ready: true, running: false };

export function activate(host) {
  const { h } = host;

  const LABELS = {
    needsInput: () => host.t("等你回答", "Waiting for you"),
    blocked: () => host.t("出错", "Error"),
    ready: () => host.t("跑完待看", "Done, not seen"),
    running: () => host.t("运行中", "Running"),
  };

  /** 当前要亮的状态：最急的那个，且在设置里开着；没有就是 null。 */
  function useGlowState() {
    const snapshot = host.sessions.use();
    const enabled = host.storage.use("states", DEFAULTS);
    const state = snapshot.state;
    return state !== "idle" && enabled[state] ? state : null;
  }

  function Glow() {
    const state = useGlowState();
    const intensity = host.storage.use("intensity", 24);
    if (!state) return null;
    return h("div", {
      className: "ccp-edge-glow",
      "data-state": state,
      style: { "--ccp-glow-color": COLORS[state], "--ccp-glow-size": `${intensity}px` },
    });
  }

  function StatusDot() {
    host.useLang();
    const state = useGlowState();
    const counts = host.sessions.use().counts;
    if (!state) return null;
    const label = `${LABELS[state]()} · ${counts[state]}`;
    return h(
      "span",
      { className: "ccp-edge-glow-dot", title: label, "aria-label": label },
      h("span", { className: "ccp-edge-glow-dot-mark", style: { background: COLORS[state] } }),
      counts[state],
    );
  }

  function Settings() {
    host.useLang();
    const enabled = host.storage.use("states", DEFAULTS);
    const intensity = host.storage.use("intensity", 24);
    const toggle = (key) => host.storage.set("states", { ...enabled, [key]: !enabled[key] });
    return h(
      "div",
      { className: "ccp-edge-glow-settings" },
      h("div", { className: "ccp-edge-glow-hint" }, host.t("哪些状态会亮：", "Glow for:")),
      Object.keys(COLORS).map((key) =>
        h(
          "label",
          { key, className: "ccp-edge-glow-option" },
          h("input", { type: "checkbox", checked: Boolean(enabled[key]), onChange: () => toggle(key) }),
          h("span", { className: "ccp-edge-glow-swatch", style: { background: COLORS[key] } }),
          LABELS[key](),
        ),
      ),
      h(
        "label",
        { className: "ccp-edge-glow-option" },
        host.t("光晕宽度", "Glow width"),
        h("input", {
          type: "range",
          min: 8,
          max: 64,
          step: 4,
          value: intensity,
          onChange: (event) => host.storage.set("intensity", Number(event.target.value)),
        }),
        `${intensity}px`,
      ),
    );
  }

  host.register("app.overlay", Glow);
  host.register("statusbar.item", StatusDot);
  host.settings(Settings);
}
