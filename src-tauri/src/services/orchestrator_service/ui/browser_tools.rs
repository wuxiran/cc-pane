//! 内置浏览器：`open_browser_tab` / `browser_*` MCP 工具（`browser_tool_router`）、
//! 原生 webview 补建 `ensure_browser_webview`、core instructions 的浏览器一行。
use super::*;
pub(super) use cc_panes_orchestrator::service::browser_tools::{
    McpBrowserClickParams, McpBrowserElementParams, McpBrowserEvaluateParams, McpBrowserFillParams,
    McpBrowserKeyParams, McpBrowserNavigateParams, McpBrowserScrollParams, McpBrowserTabParams,
    McpOpenBrowserTabParams,
};

/// open_browser_tab 之后原生 webview 的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BrowserWebviewAttach {
    /// 前端挂载时建好的（标签可见）。
    Frontend,
    /// 前端没建，后端按隐藏状态补建的。
    Background,
}

/// 前端按真实视口建 webview 的宽限期；过了仍没有就由后端隐藏补建。
pub(super) const BROWSER_FRONTEND_GRACE: std::time::Duration =
    std::time::Duration::from_millis(1500);
/// 宽限期内探测前端 webview 的间隔。
pub(super) const BROWSER_FRONTEND_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// 给前端一点时间按真实视口建 webview；超时仍没有就由后端隐藏补建。
pub(super) async fn ensure_browser_webview(
    browser: &Arc<dyn BrowserControl>,
    tab_id: &str,
    url: &str,
) -> Result<BrowserWebviewAttach, String> {
    let manager = Arc::clone(browser);
    let deadline = tokio::time::Instant::now() + BROWSER_FRONTEND_GRACE;
    while tokio::time::Instant::now() < deadline {
        if manager.contains(tab_id) {
            return Ok(BrowserWebviewAttach::Frontend);
        }
        tokio::time::sleep(BROWSER_FRONTEND_POLL).await;
    }
    let tab_id = tab_id.to_string();
    let url = url.to_string();
    let created = tokio::task::spawn_blocking(move || {
        manager
            .ensure_background(&tab_id, &url)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("browser create task failed: {error}"))??;
    Ok(if created {
        BrowserWebviewAttach::Background
    } else {
        BrowserWebviewAttach::Frontend
    })
}

/// 前端对 `orchestrator-open-browser-tab` 的应答里取实际 tabId（空白视为无效）。
pub(super) fn browser_tab_id_from_response(response: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(response)
        .ok()
        .and_then(|value| {
            value
                .get("tabId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .filter(|value| !value.trim().is_empty())
}

/// 前端确认实际 tabId 的等待上限；与之后 [`BROWSER_FRONTEND_GRACE`] 的 webview 宽限期分开计。
pub(super) const BROWSER_OPEN_REPLY_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(2);

/// 发 `orchestrator-open-browser-tab` 给主窗口并等前端回实际 tabId（先登记 pending 再发，
/// 发送失败立即放弃）。`Err` 是工具直接返回的错误文本。
pub(super) async fn request_open_browser_tab(
    ui: &dyn ports::OrchestratorUi,
    request_id: String,
    event: &BrowserOpenTabEvent,
) -> Result<String, String> {
    let query = ports::FrontendQuery {
        event: events::OPEN_BROWSER_TAB,
        target: Some(events::MAIN_WINDOW),
        request_id,
        timeout: BROWSER_OPEN_REPLY_TIMEOUT,
        on_emit_error: ports::OnEmitError::Abort,
    };
    ui.query_frontend(query, event)
        .await
        .map_err(|error| match error {
            ports::FrontendQueryError::Emit(error) => format!("错误: 无法打开浏览器标签: {error}"),
            ports::FrontendQueryError::Closed(_) => "错误: 浏览器标签应答通道已关闭".to_string(),
            ports::FrontendQueryError::Timeout => {
                "错误: 打开浏览器标签超时，前端未确认实际 tabId".to_string()
            }
        })
}

/// `browser_close`：先关原生视图，成功后才通知主窗口关前端标签。
pub(super) fn close_browser_tab_and_sync(
    browser: &dyn BrowserControl,
    ui: &dyn ports::OrchestratorUi,
    tab_id: &str,
) -> String {
    match browser.close(tab_id) {
        Ok(()) => match ui.emit_to(
            events::MAIN_WINDOW,
            events::CLOSE_BROWSER_TAB,
            &serde_json::json!({"tabId":tab_id}),
        ) {
            Ok(()) => serde_json::json!({"success":true,"tabId":tab_id}).to_string(),
            Err(error) => format!("错误: 浏览器视图已关闭，但标签同步失败: {error}"),
        },
        Err(error) => format!("错误: {error}"),
    }
}

/// `open_browser_tab` 拿到前端应答之后的收尾：取应答里的**实际** tabId（前端复用已有标签时
/// 与事件里预分配的 `event.tab_id` 不同），确保它的原生 webview 存在，再拼工具结果。
/// 从工具方法里拆出来只为可测（工具方法要 AppState / emit），行为不变。
pub(super) async fn finish_open_browser_tab(
    browser: &Arc<dyn BrowserControl>,
    event: &BrowserOpenTabEvent,
    response: &str,
) -> String {
    let actual_tab_id = browser_tab_id_from_response(response);
    let Some(actual_tab_id) = actual_tab_id else {
        return "错误: 前端未返回有效的浏览器 tabId".to_string();
    };
    // 前端只在标签可见时建原生 webview。标签落在用户没在看的布局里时，
    // 不补建的话后续 browser_* 工具全会报 unknown browser tab。
    let attached = match ensure_browser_webview(browser, &actual_tab_id, &event.url).await {
        Ok(attached) => attached,
        Err(error) => {
            return format!(
                "错误: 标签 {actual_tab_id} 已打开，但浏览器页面没能创建，后续浏览器工具无法操作它: {error}"
            )
        }
    };
    let mut result = serde_json::json!({
        "success": true,
        "tabId": actual_tab_id,
        "url": event.url,
        "title": event.title,
    });
    if attached == BrowserWebviewAttach::Background {
        result["background"] = serde_json::Value::Bool(true);
        result["note"] = serde_json::Value::String(
            "标签在用户当前没在看的布局里，页面已在后台加载，browser_* 工具可以直接用".into(),
        );
    }
    result.to_string()
}

// ============ 函数体（`LocalDesktopTools` 调用；声明见 `browser_tool_router`） ============

/// `open_browser_tab`：调用方身份（`launchId`）是软依赖，解析不出就退回当前布局。
pub(super) async fn open_browser_tab(
    state: &AppState,
    params: McpOpenBrowserTabParams,
    caller_launch_id: Option<&str>,
) -> String {
    let reuse = params.reuse.unwrap_or(true);
    // 调用方身份是**软**依赖：解析不出（UI/外部调用）就退回当前布局，不拒绝这次打开。
    let caller_session_id =
        resolve_caller_session_id_for_launch_id(state, caller_launch_id, "open_browser_tab").ok();
    info!(
        url = %params.url,
        pane_id = ?params.pane_id,
        reuse,
        caller = ?caller_session_id,
        "mcp::open_browser_tab"
    );
    let mut event = match BrowserOpenTabEvent::try_new_with(
        &params.url,
        None,
        params.pane_id.as_deref(),
        reuse,
    ) {
        Ok(event) => event,
        Err(error) => return format!("错误: {error}"),
    };
    let request_id = uuid::Uuid::new_v4().to_string();
    event.request_id = Some(request_id.clone());
    event.caller_session_id = caller_session_id;
    let response = match request_open_browser_tab(state.ui.as_ref(), request_id, &event).await {
        Ok(response) => response,
        Err(error) => return error,
    };
    finish_open_browser_tab(&state.browser_control, &event, &response).await
}

pub(super) async fn browser_navigate(state: &AppState, params: McpBrowserNavigateParams) -> String {
    debug!(tab_id = %params.tab_id, url = %params.url, "mcp::browser_navigate");
    let manager = &state.browser_control;
    match manager.navigate(&params.tab_id, &params.url) {
        Ok(()) => serde_json::json!({
            "success": true,
            "tabId": params.tab_id,
            "url": params.url,
        })
        .to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_evaluate(state: &AppState, params: McpBrowserEvaluateParams) -> String {
    debug!(tab_id = %params.tab_id, script_len = params.js.len(), "mcp::browser_evaluate");
    let manager = &state.browser_control;
    match manager.evaluate(&params.tab_id, &params.js).await {
        Ok(result) => serde_json::json!({
            "success": true,
            "tabId": params.tab_id,
            "result": result,
        })
        .to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_screenshot(state: &AppState, params: McpBrowserTabParams) -> String {
    debug!(tab_id = %params.tab_id, "mcp::browser_screenshot");
    let manager = &state.browser_control;
    match manager
        .screenshot(&params.tab_id, &ScreenshotService::screenshots_dir())
        .await
    {
        Ok(path) => serde_json::json!({
            "success": true,
            "tabId": params.tab_id,
            "path": path.to_string_lossy(),
        })
        .to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_click(state: &AppState, params: McpBrowserClickParams) -> String {
    debug!(tab_id = %params.tab_id, x = params.x, y = params.y, "mcp::browser_click");
    let manager = &state.browser_control;
    match manager.click(&params.tab_id, params.x, params.y).await {
        Ok(()) => serde_json::json!({
            "success": true,
            "tabId": params.tab_id,
            "x": params.x,
            "y": params.y,
        })
        .to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_list_tabs(state: &AppState) -> String {
    let manager = &state.browser_control;
    match manager.list_tabs() {
        Ok(tabs) => serde_json::json!({"success":true,"tabs":tabs}).to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_snapshot(state: &AppState, params: McpBrowserTabParams) -> String {
    let manager = &state.browser_control;
    match manager.snapshot(&params.tab_id).await {
        Ok(snapshot) => {
            serde_json::json!({"success":true,"tabId":params.tab_id,"snapshot":snapshot})
                .to_string()
        }
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_click_element(
    state: &AppState,
    params: McpBrowserElementParams,
) -> String {
    let manager = &state.browser_control;
    match manager
        .click_element(&params.tab_id, &params.page_token, params.element_id)
        .await
    {
        Ok(()) => serde_json::json!({"success":true,"tabId":params.tab_id}).to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_fill(state: &AppState, params: McpBrowserFillParams) -> String {
    let manager = &state.browser_control;
    match manager
        .fill(
            &params.tab_id,
            &params.page_token,
            params.element_id,
            &params.text,
        )
        .await
    {
        Ok(()) => serde_json::json!({"success":true,"tabId":params.tab_id}).to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_press_key(state: &AppState, params: McpBrowserKeyParams) -> String {
    let manager = &state.browser_control;
    match manager
        .press_key(&params.tab_id, &params.page_token, &params.key)
        .await
    {
        Ok(()) => serde_json::json!({"success":true,"tabId":params.tab_id}).to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_scroll(state: &AppState, params: McpBrowserScrollParams) -> String {
    let manager = &state.browser_control;
    match manager
        .scroll(
            &params.tab_id,
            &params.page_token,
            params.delta_x,
            params.delta_y,
        )
        .await
    {
        Ok(()) => serde_json::json!({"success":true,"tabId":params.tab_id}).to_string(),
        Err(error) => format!("错误: {error}"),
    }
}

pub(super) async fn browser_close(state: &AppState, params: McpBrowserTabParams) -> String {
    close_browser_tab_and_sync(
        state.browser_control.as_ref(),
        state.ui.as_ref(),
        &params.tab_id,
    )
}

#[cfg(test)]
#[path = "browser_events_tests.rs"]
mod browser_events_tests;
