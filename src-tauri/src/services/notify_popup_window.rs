//! 通知卡片窗口的生命周期：按需创建（get-or-create 单例）、无卡即销毁、定位与尺寸。
//!
//! 设计取舍（详见 CLAUDE.md 两条坑）：
//! - **绝不预创建 / 长期隐藏**：长期隐藏的 WebView2 会失效并引发 emit 洪水，所以卡片全部关掉
//!   就 `destroy()`，下一张卡再建。通知是低频事件，重建一个小 WebView 的成本可以接受。
//! - **显示时不抢焦点**：只在建窗时以 `visible(true) + focused(false)` 出现——macOS 走
//!   `orderFront`（不成为 key window、不激活应用），Windows 走 `SW_SHOWNOACTIVATE`。
//!   之后再也不调 `show()` / `set_focus()`（tao 的 `show()` 在 macOS 上是
//!   `makeKeyAndOrderFront`，会把正在终端里打字的焦点抢走）。新卡到来只推数据 + 改尺寸。
//! - **被遮挡的 WKWebView 不绘制**：窗口是置顶浮层，建出来就在最前面，不会被遮挡，
//!   因此不需要像普通后台建窗那样补 `set_focus`。
//! - **默认只待在主窗口所在的桌面**：用户在别的桌面（Space）时卡片先留在队列里，切回来
//!   再建窗；屏幕也跟主窗口，不跟光标。主窗口收进托盘 / 最小化时没有「所在桌面」，卡片
//!   在所有桌面都显示。每次来新卡、切桌面、主窗口获得焦点都重新判断一次（`plan_desktop`），
//!   主窗口换了桌面卡片跟着换。设置里的 `popup_follow_desktop` 恢复「在哪个桌面都弹」。
//!   macOS 的部分在 `notify_popup_macos.rs`；Linux 没有接入判断，一直在所有工作区显示。
//! - 所有建窗 / 销毁都在 `spawn_blocking` 里做：同步命令跑在主线程上，在主线程同步建
//!   WebView2 会死锁（见 `create_popup_terminal_window` 的注释）。

use super::notification_preferences::{now_ms, NotificationPreferenceService};
use super::notify_popup_service::{
    NotifyPopupService, PopupCard, PopupCategory, WatchEntry, WorkArea,
    NOTIFY_POPUP_AUTO_POP_OUT_EVENT, NOTIFY_POPUP_CARDS_EVENT, NOTIFY_POPUP_CLOSED_EVENT,
    NOTIFY_POPUP_DISMISSED_EVENT, NOTIFY_POPUP_LABEL,
};
use crate::services::SettingsService;
use std::sync::Arc;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use tauri_plugin_notification::NotificationExt;
use tracing::{debug, warn};

/// 卡片窗口宽度（逻辑像素），与主窗口内通知栈同宽。
pub const POPUP_WIDTH: f64 = 380.0;
/// 与工作区边缘的间距（逻辑像素）。
pub const POPUP_MARGIN: f64 = 12.0;
/// 首帧还没量到内容高度时的估计值（约一张带回复框的卡）。
const INITIAL_HEIGHT: f64 = 170.0;
const MIN_HEIGHT: f64 = 48.0;
/// 「完成时直接弹出终端」等主窗口回执的上限。
const AUTO_POP_OUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// 卡片窗口贴靠的角。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupAnchor {
    TopRight,
    BottomRight,
}

/// 选一个不和系统通知打架的角：macOS 的通知横幅在右上角 → 卡片放右下；
/// Windows 的 toast 从右下角（任务栏上方）弹出 → 卡片放右上。Linux 各桌面不一，取右上。
pub fn default_anchor() -> PopupAnchor {
    if cfg!(target_os = "macos") {
        PopupAnchor::BottomRight
    } else {
        PopupAnchor::TopRight
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupGeometry {
    /// 物理像素（桌面全局坐标）。
    pub x: i32,
    pub y: i32,
    /// 逻辑像素。
    pub width: f64,
    pub height: f64,
}

/// 由工作区 + 内容高度算出窗口位置与尺寸。高度夹在 [MIN, 工作区高 - 2×边距] 之间，
/// 超出时窗口内滚动（前端最多叠 4 张，正常到不了上限）。
pub fn popup_geometry(area: WorkArea, content_height: f64, anchor: PopupAnchor) -> PopupGeometry {
    let scale = if area.scale.is_finite() && area.scale > 0.0 {
        area.scale
    } else {
        1.0
    };
    let area_w = area.width as f64 / scale;
    let area_h = area.height as f64 / scale;
    let width = POPUP_WIDTH.min((area_w - 2.0 * POPUP_MARGIN).max(MIN_HEIGHT));
    let max_height = (area_h - 2.0 * POPUP_MARGIN).max(MIN_HEIGHT);
    let wanted = if content_height.is_finite() {
        content_height
    } else {
        INITIAL_HEIGHT
    };
    let height = wanted.clamp(MIN_HEIGHT, max_height).ceil();
    let x = area.x as f64 + (area_w - width - POPUP_MARGIN) * scale;
    let y = match anchor {
        PopupAnchor::TopRight => area.y as f64 + POPUP_MARGIN * scale,
        PopupAnchor::BottomRight => area.y as f64 + (area_h - height - POPUP_MARGIN) * scale,
    };
    PopupGeometry {
        x: x.round() as i32,
        y: y.round() as i32,
        width,
        height,
    }
}

/// 首帧前给 <html> 打透明标记（不受 CSP 限制），index.html 据此把背景置透明。
const TRANSPARENT_INIT_SCRIPT: &str = r#"(function () {
  var mark = function () {
    var el = document.documentElement;
    if (!el) return false;
    el.setAttribute("data-transparent-window", "");
    return true;
  };
  if (mark()) return;
  new MutationObserver(function (_records, observer) {
    if (mark()) observer.disconnect();
  }).observe(document, { childList: true });
})();"#;

pub(super) fn service(app: &AppHandle) -> Option<Arc<NotifyPopupService>> {
    app.try_state::<Arc<NotifyPopupService>>()
        .map(|state| state.inner().clone())
}

/// 桌面运行时都有这个服务；没有（测试 / 精简构建）时通知层回退到系统通知。
pub fn popup_supported(app: &AppHandle) -> bool {
    service(app).is_some()
}

fn emit_to_main<S: serde::Serialize + Clone>(app: &AppHandle, event: &str, payload: S) -> bool {
    if !crate::webview_reliability::webview_emits_allowed() {
        return false;
    }
    match app.emit_to("main", event, payload) {
        Ok(()) => true,
        Err(error) => {
            debug!(%error, event, "notify-popup: emit to main failed");
            false
        }
    }
}

fn announce_dismissed(app: &AppHandle, ids: Vec<String>) {
    if !ids.is_empty() {
        emit_to_main(app, NOTIFY_POPUP_DISMISSED_EVENT, ids);
    }
}

/// 会话当前是否「被盯着」：它可见的某个窗口正处于焦点。
pub fn is_session_watched(app: &AppHandle, session_id: &str) -> bool {
    let Some(service) = service(app) else {
        return false;
    };
    service
        .watching_windows(session_id)
        .iter()
        .any(|label| window_focused(app, label))
}

fn window_focused(app: &AppHandle, label: &str) -> bool {
    app.get_webview_window(label)
        .and_then(|window| window.is_focused().ok())
        .unwrap_or(false)
}

/// 入队一张卡并刷新窗口（必要时建窗）。静音期间不入队：「弹出终端」回执失败 / 超时的
/// 回退不经过投递决策，要在这里再挡一次。
pub fn present_card(app: &AppHandle, card: PopupCard) {
    let Some(service) = service(app) else {
        return;
    };
    if is_muted(app, &card.session_id) {
        service.hold_muted(card);
        return;
    }
    let replaced = service.upsert(card.clone());
    announce_dismissed(app, replaced);
    schedule_sync(app, Some(card));
}

pub(super) fn is_muted(app: &AppHandle, session_id: &str) -> bool {
    app.try_state::<Arc<NotificationPreferenceService>>()
        .is_some_and(|prefs| prefs.snoozed(Some(session_id), now_ms()))
}

/// 开始静音：立刻收走屏幕上的卡片。它们仍是未读，留在通知历史里；等人回答的那些记下来，
/// 静音结束时还没处理就再出一次（`NotificationService::resurface_waiting`）。
pub fn clear_cards(app: &AppHandle) {
    let Some(service) = service(app) else {
        return;
    };
    service.clear();
    schedule_sync(app, None);
}

/// 主窗口可能换了桌面、或者用户切换了桌面：重新判断卡片该在哪个桌面显示。
#[cfg(target_os = "macos")]
pub fn on_active_space_changed(app: &AppHandle) {
    if service(app).is_some_and(|service| !service.is_empty()) {
        schedule_sync(app, None);
    }
}

fn follows_desktop(app: &AppHandle) -> bool {
    app.try_state::<Arc<SettingsService>>()
        .is_some_and(|settings| settings.get_settings().notification.popup_follow_desktop)
}

/// 主窗口相对用户当前桌面的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) enum MainDesktop {
    /// 收进托盘 / 最小化：没有「所在桌面」。
    Nowhere,
    Here,
    Elsewhere,
}

/// 已有的卡片窗口在哪。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) struct PopupDesktop {
    pub here: bool,
    /// 当前设成了在所有桌面显示。
    pub everywhere: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopPlan {
    /// 在所有桌面显示（建窗，或把已有窗口改成这样）。
    Everywhere,
    /// 固定在当前桌面（建窗，或把已有窗口搬过来）。
    Here,
    /// 已有窗口位置正确，不动。
    Keep,
    /// 主窗口在别的桌面：此刻不显示，切过去时再建。
    Hold,
}

fn plan_desktop(
    follow_desktop: bool,
    main: MainDesktop,
    popup: Option<PopupDesktop>,
) -> DesktopPlan {
    if follow_desktop || main == MainDesktop::Nowhere {
        return match popup {
            Some(popup) if popup.everywhere => DesktopPlan::Keep,
            _ => DesktopPlan::Everywhere,
        };
    }
    match (main, popup) {
        (MainDesktop::Elsewhere, None) => DesktopPlan::Hold,
        // 主窗口走了、卡片还在眼前：收掉，用户切到主窗口的桌面时再建。
        (MainDesktop::Elsewhere, Some(popup)) if popup.here => DesktopPlan::Hold,
        // 两个都不在眼前，多半在一起；不在一起的话切过去时会搬。
        (MainDesktop::Elsewhere, Some(_)) => DesktopPlan::Keep,
        (_, Some(popup)) if popup.here && !popup.everywhere => DesktopPlan::Keep,
        _ => DesktopPlan::Here,
    }
}

#[cfg(target_os = "macos")]
fn current_desktop_plan(
    app: &AppHandle,
    follow_desktop: bool,
    popup: Option<&WebviewWindow>,
) -> DesktopPlan {
    use super::notify_popup_macos::{main_desktop, popup_desktop};
    plan_desktop(follow_desktop, main_desktop(app), popup.map(popup_desktop))
}

/// Windows 虚拟桌面 / Linux 工作区没有接入判断：建一次就不再动。Linux 沿用一直以来的
/// 「所有工作区都显示」，否则切走之后就看不到了。
#[cfg(not(target_os = "macos"))]
fn current_desktop_plan(
    _app: &AppHandle,
    follow_desktop: bool,
    popup: Option<&WebviewWindow>,
) -> DesktopPlan {
    if popup.is_some() {
        DesktopPlan::Keep
    } else if follow_desktop || cfg!(target_os = "linux") {
        plan_desktop(true, MainDesktop::Here, None)
    } else {
        plan_desktop(false, MainDesktop::Here, None)
    }
}

/// 「完成时直接弹出终端」：请主窗口弹出该会话的标签；主窗口回执失败（或根本发不出去）
/// 时回退成普通卡片，保证这件事至少有一个可见的提示。
pub fn request_auto_pop_out(app: &AppHandle, card: PopupCard) {
    let Some(service) = service(app) else {
        return;
    };
    service.push_pending_pop_out(card.clone());
    let payload = serde_json::json!({ "cardId": card.id, "sessionId": card.session_id });
    if !emit_to_main(app, NOTIFY_POPUP_AUTO_POP_OUT_EVENT, payload) {
        if let Some(card) = service.take_pending_pop_out(&card.id) {
            present_card(app, card);
        }
        return;
    }
    // 主窗口迟迟不回执（WebView 挂起 / 事件丢失）：超时后同样回退成卡片。
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(AUTO_POP_OUT_TIMEOUT).await;
        if let Some(service) = self::service(&app) {
            if let Some(card) = service.take_pending_pop_out(&card.id) {
                warn!(card_id = %card.id, "notify-popup: auto pop-out not acknowledged; showing card");
                present_card(&app, card);
            }
        }
    });
}

pub fn resolve_auto_pop_out(app: &AppHandle, card_id: &str, popped_out: bool) {
    let Some(service) = service(app) else {
        return;
    };
    if let Some(card) = service.take_pending_pop_out(card_id) {
        if !popped_out {
            present_card(app, card);
        }
    }
}

pub fn dismiss_card(app: &AppHandle, id: &str) {
    let Some(service) = service(app) else {
        return;
    };
    if service.dismiss(id) {
        announce_dismissed(app, vec![id.to_string()]);
        schedule_sync(app, None);
    }
}

/// 主窗口上报可见会话；顺带收起此刻正被盯着的会话的卡片。
pub fn report_watch(app: &AppHandle, entries: Vec<WatchEntry>) {
    let Some(service) = service(app) else {
        return;
    };
    service.set_watch(entries);
    let watched: Vec<String> = service
        .carded_sessions()
        .into_iter()
        .filter(|session| is_session_watched(app, session))
        .collect();
    dismiss_sessions(app, &service, &watched);
}

/// 某个窗口获得焦点：在该窗口里可见的会话视为「已看过」，收起它们的卡片。
pub fn on_window_focused(app: &AppHandle, label: &str) {
    if label == NOTIFY_POPUP_LABEL {
        return;
    }
    let Some(service) = service(app) else {
        return;
    };
    let sessions = service.carded_sessions_visible_in(label);
    dismiss_sessions(app, &service, &sessions);
    // 主窗口从托盘回来 / 搬到了别的桌面：卡片跟着它。
    #[cfg(target_os = "macos")]
    if label == "main" {
        on_active_space_changed(app);
    }
}

fn dismiss_sessions(app: &AppHandle, service: &NotifyPopupService, sessions: &[String]) {
    let removed = service.dismiss_sessions(sessions);
    if !removed.is_empty() {
        announce_dismissed(app, removed);
        schedule_sync(app, None);
    }
}

/// 卡片窗口上报内容高度：按新高度重算尺寸与位置。
pub fn resize(app: &AppHandle, content_height: f64) {
    let Some(service) = service(app) else {
        return;
    };
    if !content_height.is_finite() || content_height <= 0.0 {
        return;
    }
    service.set_content_height(content_height);
    let Some(window) = app.get_webview_window(NOTIFY_POPUP_LABEL) else {
        return;
    };
    let Some(area) = service
        .work_area()
        .or_else(|| pick_work_area(app, follows_desktop(app)))
    else {
        return;
    };
    apply_geometry(
        &window,
        popup_geometry(area, content_height, default_anchor()),
    );
}

fn apply_geometry(window: &WebviewWindow, geometry: PopupGeometry) {
    // 先定位再改尺寸：Windows 跨不同 DPI 屏时逻辑尺寸按窗口所在屏换算。
    if let Err(error) = window.set_position(PhysicalPosition::new(geometry.x, geometry.y)) {
        debug!(%error, "notify-popup: set_position failed");
    }
    if let Err(error) = window.set_size(LogicalSize::new(geometry.width, geometry.height)) {
        debug!(%error, "notify-popup: set_size failed");
    }
}

/// 主窗口所在的屏；`follow_desktop` 时改用建窗那一刻光标所在的屏。都拿不到用主屏。
fn pick_work_area(app: &AppHandle, follow_desktop: bool) -> Option<WorkArea> {
    let cursor_monitor = || {
        app.cursor_position()
            .ok()
            .and_then(|point| app.monitor_from_point(point.x, point.y).ok().flatten())
    };
    let monitor = follow_desktop
        .then(cursor_monitor)
        .flatten()
        .or_else(|| {
            app.get_webview_window("main")
                .and_then(|window| window.current_monitor().ok().flatten())
        })
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    Some(WorkArea {
        x: area.position.x,
        y: area.position.y,
        width: area.size.width,
        height: area.size.height,
        scale: monitor.scale_factor(),
    })
}

fn schedule_sync(app: &AppHandle, fallback: Option<PopupCard>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || sync_window(&app, fallback));
}

/// 让窗口与卡片队列一致：空 → 销毁；非空 → 有窗推数据（必要时换桌面），无窗建窗。
fn sync_window(app: &AppHandle, fallback: Option<PopupCard>) {
    let Some(service) = service(app) else {
        return;
    };
    let _guard = service
        .window_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let existing = app.get_webview_window(NOTIFY_POPUP_LABEL);
    if service.is_empty() {
        if let Some(window) = existing {
            destroy_window(app, &service, &window);
        }
        return;
    }
    let follow_desktop = follows_desktop(app);
    let plan = current_desktop_plan(app, follow_desktop, existing.as_ref());
    if plan == DesktopPlan::Hold {
        debug!("notify-popup: main window is on another desktop; holding cards");
        if let Some(window) = existing {
            destroy_window(app, &service, &window);
        }
        return;
    }
    if let Some(window) = existing {
        place_existing(app, &service, &window, plan, follow_desktop);
        push_cards(app, &service);
        return;
    }
    create_window(app, &service, plan, follow_desktop, fallback);
}

fn destroy_window(app: &AppHandle, service: &NotifyPopupService, window: &WebviewWindow) {
    if let Err(error) = window.destroy() {
        warn!(%error, "notify-popup: destroy failed");
    }
    service.reset_window_state();
    emit_to_main(app, NOTIFY_POPUP_CLOSED_EVENT, ());
}

fn push_cards(app: &AppHandle, service: &NotifyPopupService) {
    if !crate::webview_reliability::webview_emits_allowed() {
        return;
    }
    if let Err(error) = app.emit_to(
        NOTIFY_POPUP_LABEL,
        NOTIFY_POPUP_CARDS_EVENT,
        service.cards(),
    ) {
        debug!(%error, "notify-popup: push cards failed");
    }
}

/// 把已有窗口换到该在的桌面，不销毁重建：卡片的回复框里可能有没发出去的字。
fn place_existing(
    app: &AppHandle,
    service: &NotifyPopupService,
    window: &WebviewWindow,
    plan: DesktopPlan,
    follow_desktop: bool,
) {
    // 主窗口可能换了屏（每块屏有各自的桌面）；屏没变就不动位置。
    let area = pick_work_area(app, follow_desktop);
    if !follow_desktop && area.is_some() && area != service.work_area() {
        service.set_work_area(area);
        if let Some(area) = area {
            let height = service.content_height().unwrap_or(INITIAL_HEIGHT);
            apply_geometry(window, popup_geometry(area, height, default_anchor()));
        }
    }
    #[cfg(target_os = "macos")]
    if plan != DesktopPlan::Keep {
        super::notify_popup_macos::place_and_show(window, plan == DesktopPlan::Everywhere);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = plan;
}

fn create_window(
    app: &AppHandle,
    service: &NotifyPopupService,
    plan: DesktopPlan,
    follow_desktop: bool,
    fallback: Option<PopupCard>,
) {
    let everywhere = plan == DesktopPlan::Everywhere;
    let area = pick_work_area(app, follow_desktop);
    service.set_work_area(area);
    let height = service.content_height().unwrap_or(INITIAL_HEIGHT);
    let geometry = area.map(|area| popup_geometry(area, height, default_anchor()));
    match build_window(app, geometry, area.map(|a| a.scale), everywhere) {
        // 窗口挂载后自己拉全量卡片（get_notify_popup_cards），这里不必推。
        Ok(window) => {
            if let Some(geometry) = geometry {
                apply_geometry(&window, geometry);
            }
            #[cfg(target_os = "macos")]
            if !everywhere {
                super::notify_popup_macos::place_and_show(&window, false);
            }
        }
        Err(error) => {
            warn!(%error, "notify-popup: window creation failed; falling back to system notification");
            if let Some(card) = fallback {
                service.dismiss(&card.id);
                show_system_fallback(app, &card);
            }
        }
    }
}

fn build_window(
    app: &AppHandle,
    geometry: Option<PopupGeometry>,
    scale: Option<f64>,
    everywhere: bool,
) -> tauri::Result<WebviewWindow> {
    // macOS 上固定在一个桌面的窗口要先设好 Space 行为再显示，由 place_and_show 显示。
    let visible = everywhere || !cfg!(target_os = "macos");
    let mut builder = WebviewWindowBuilder::new(
        app,
        NOTIFY_POPUP_LABEL,
        WebviewUrl::App("index.html?mode=notify-popup".into()),
    )
    .title("CC-Panes")
    .inner_size(
        geometry.map_or(POPUP_WIDTH, |g| g.width),
        geometry.map_or(INITIAL_HEIGHT, |g| g.height),
    )
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .background_color(tauri::window::Color(0, 0, 0, 0))
    .initialization_script(TRANSPARENT_INIT_SCRIPT)
    .shadow(false)
    .always_on_top(true)
    .visible_on_all_workspaces(everywhere)
    .skip_taskbar(true)
    // 第一下点击直接派发给网页（不只是激活窗口），按钮一点即响应。
    .accept_first_mouse(true)
    // 关键：建窗即可见但不获取焦点（见模块注释）。
    .focused(false)
    .visible(visible);
    if let (Some(geometry), Some(scale)) = (geometry, scale) {
        builder = builder.position(geometry.x as f64 / scale, geometry.y as f64 / scale);
    }
    builder.build()
}

pub(super) fn show_system_fallback(app: &AppHandle, card: &PopupCard) {
    let mut builder = app.notification().builder().title(&card.title);
    if let Some(body) = card.body.as_deref() {
        builder = builder.body(body);
    }
    if let Err(error) = builder.show() {
        warn!(%error, "notify-popup: system notification fallback failed");
    }
}

/// 构造卡片（NotificationService 用）。
#[allow(clippy::too_many_arguments)]
pub fn build_card(
    app: &AppHandle,
    id: String,
    timestamp: u64,
    session_id: &str,
    category: PopupCategory,
    kind: &str,
    title: &str,
    body: Option<&str>,
    input_placeholder: Option<&str>,
) -> PopupCard {
    let duration_ms = service(app).and_then(|service| service.turn_elapsed_ms(session_id));
    PopupCard {
        id,
        session_id: session_id.to_string(),
        category,
        kind: kind.to_string(),
        title: title.to_string(),
        body: body.map(str::to_string),
        timestamp,
        duration_ms,
        input_placeholder: input_placeholder.map(str::to_string),
    }
}

#[cfg(test)]
#[path = "notify_popup_window_tests.rs"]
mod tests;
