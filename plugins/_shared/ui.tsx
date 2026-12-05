// CC-Panes 官方插件共用的 UI 小套件。不是宿主接口：构建时打进每个用到它的插件（web.js + styles.css），
// 所以插件的 plugin.json 要写 `"styles": ["styles.css"]`。样式全取宿主主题变量（ui.css，类名 ccpui- 前缀）。
//
//   import { Button, Modal, Tabs } from "@ccpanes/ui";
//
// 只用宿主共享的 React（构建会把 react / react-dom 换成宿主那一份），不依赖任何第三方 UI 库。
import {
  useEffect,
  useId,
  useRef,
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type Ref,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from "react";
import { createPortal } from "react-dom";
import "./ui.css";

function cx(...names: Array<string | false | null | undefined>): string {
  return names.filter(Boolean).join(" ");
}

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: "sm" | "md";
  /** 显示转圈并禁用。 */
  loading?: boolean;
  ref?: Ref<HTMLButtonElement>;
}

export function Button({ variant = "secondary", size = "md", loading = false, className, disabled, children, type = "button", ...rest }: ButtonProps) {
  return (
    <button
      {...rest}
      type={type}
      className={cx("ccpui-btn", className)}
      data-variant={variant}
      data-size={size}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
    >
      {loading && <Spinner />}
      {children}
    </button>
  );
}

export interface InputProps extends InputHTMLAttributes<HTMLInputElement> {
  ref?: Ref<HTMLInputElement>;
}

export function Input({ className, ...rest }: InputProps) {
  return <input {...rest} className={cx("ccpui-input", className)} />;
}

export interface TextareaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  ref?: Ref<HTMLTextAreaElement>;
}

export function Textarea({ className, rows = 4, ...rest }: TextareaProps) {
  return <textarea {...rest} rows={rows} className={cx("ccpui-textarea", className)} />;
}

export interface SelectOption {
  value: string;
  label: ReactNode;
  disabled?: boolean;
}

export interface SelectProps extends Omit<SelectHTMLAttributes<HTMLSelectElement>, "onChange" | "value"> {
  value: string;
  options: readonly SelectOption[];
  onChange: (value: string) => void;
  /** 值为空时显示的占位项。 */
  placeholder?: string;
}

/** 原生 <select>（键盘、读屏都现成），只换外观。 */
export function Select({ value, options, onChange, placeholder, className, ...rest }: SelectProps) {
  return (
    <select {...rest} value={value} onChange={(event) => onChange(event.target.value)} className={cx("ccpui-select", className)}>
      {placeholder !== undefined && (
        <option value="" disabled>
          {placeholder}
        </option>
      )}
      {options.map((option) => (
        <option key={option.value} value={option.value} disabled={option.disabled}>
          {typeof option.label === "string" ? option.label : option.value}
        </option>
      ))}
    </select>
  );
}

/** 表单行：标签 + 控件 + 说明。 */
export function Field({ label, hint, children }: { label: ReactNode; hint?: ReactNode; children: ReactNode }) {
  return (
    <div className="ccpui-field">
      <label className="ccpui-field">
        <span className="ccpui-field-label">{label}</span>
        {children}
      </label>
      {hint && <span className="ccpui-field-hint">{hint}</span>}
    </div>
  );
}

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  /** 底部按钮区。 */
  footer?: ReactNode;
  /** 最大宽度（px），默认 440。 */
  width?: number;
  /** 点遮罩是否关闭，默认 true。 */
  dismissible?: boolean;
}

/** 模态框：挂到 body，Esc / 点遮罩关闭，打开时把焦点移进去、关闭后还给原来的元素。 */
export function Modal({ open, onClose, title, description, children, footer, width = 440, dismissible = true }: ModalProps) {
  const titleId = useId();
  const panel = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const first = panel.current?.querySelector<HTMLElement>("input, textarea, select, button, [tabindex]:not([tabindex='-1'])");
    (first ?? panel.current)?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        onCloseRef.current();
      }
    };
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      previous?.focus?.();
    };
  }, [open]);

  if (!open || typeof document === "undefined") return null;
  return createPortal(
    <div
      className="ccpui-overlay"
      onMouseDown={(event) => {
        if (dismissible && event.target === event.currentTarget) onClose();
      }}
    >
      <div ref={panel} className="ccpui-modal" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1} style={{ maxWidth: width }}>
        <div className="ccpui-modal-header">
          <h2 id={titleId} className="ccpui-modal-title">
            {title}
          </h2>
          {description && <p className="ccpui-modal-description">{description}</p>}
        </div>
        {children !== undefined && <div className="ccpui-modal-body">{children}</div>}
        {footer && <div className="ccpui-modal-footer">{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}

/** 轻量提示：悬停 / 聚焦时显示一行文字（纯 CSS 定位，不做翻转避让）。 */
export function Tooltip({ content, side = "top", children }: { content: ReactNode; side?: "top" | "bottom" | "left" | "right"; children: ReactNode }) {
  const id = useId();
  return (
    <span className="ccpui-tooltip" aria-describedby={id}>
      {children}
      <span id={id} role="tooltip" className="ccpui-tooltip-content" data-side={side}>
        {content}
      </span>
    </span>
  );
}

export interface TabItem {
  value: string;
  label: ReactNode;
}

/** 标签页头（内容由调用方按 value 渲染）。←/→ 切换。 */
export function Tabs({ value, items, onChange, className }: { value: string; items: readonly TabItem[]; onChange: (value: string) => void; className?: string }) {
  const move = (delta: number) => {
    const index = items.findIndex((item) => item.value === value);
    const next = items[(index + delta + items.length) % items.length];
    if (next) onChange(next.value);
  };
  return (
    <div
      role="tablist"
      className={cx("ccpui-tabs", className)}
      onKeyDown={(event) => {
        if (event.key === "ArrowRight") move(1);
        else if (event.key === "ArrowLeft") move(-1);
      }}
    >
      {items.map((item) => (
        <button
          key={item.value}
          type="button"
          role="tab"
          className="ccpui-tab"
          aria-selected={item.value === value}
          tabIndex={item.value === value ? 0 : -1}
          onClick={() => onChange(item.value)}
        >
          {item.label}
        </button>
      ))}
    </div>
  );
}

/** 空状态：图标 + 标题 + 说明 + 主操作。 */
export function EmptyState({ icon, title, description, action }: { icon?: ReactNode; title: ReactNode; description?: ReactNode; action?: ReactNode }) {
  return (
    <div className="ccpui-empty">
      {icon && <div className="ccpui-empty-icon">{icon}</div>}
      <p className="ccpui-empty-title">{title}</p>
      {description && <p className="ccpui-empty-description">{description}</p>}
      {action}
    </div>
  );
}

export function Spinner({ label }: { label?: string }) {
  return <span className="ccpui-spinner" role={label ? "status" : undefined} aria-label={label} aria-hidden={label ? undefined : true} />;
}
