//! Tauri 插件注册。

use super::import_links::handle_second_launch;

/// updater 例外：它在 setup 里注册（需要 app handle）。
pub(super) fn register_plugins(
    builder: tauri::Builder<tauri::Wry>,
    log_level: log::LevelFilter,
) -> tauri::Builder<tauri::Wry> {
    builder
        // 单实例锁必须最先注册：残留旧实例与新实例共享 daemon/data.db 时会互相
        // 误杀会话（孤儿对账）、互相覆盖持久化状态。锁按 app identifier 派生，
        // dev（com.ccpanes.dev）与 release（com.ccpanes.app）仍可并存。
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            handle_second_launch(app, argv)
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: None,
                    }),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview),
                ])
                .level(log_level)
                // wry/WebView2 错误限流：WebView 失效时（如隐藏窗口被系统挂起）
                // 每条 emit 都会让 wry 记一条 ERROR，且日志本身还有 Webview target
                // 会再 emit 回失效 WebView，形成自放大洪水（实测 13 条/秒、
                // 10MB 日志每十几分钟滚动一次并烧满 CPU）。这里对该 target 限速，
                // 洪水最多退化为每分钟几条。
                .filter(|metadata| {
                    !metadata.target().starts_with("tauri_runtime_wry") || wry_log_allowed()
                })
                .max_file_size(10_000_000) // 10MB 单文件上限
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepAll)
                .build(),
        )
        .plugin(super::navigation_guard::plugin())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_process::init())
}

/// wry/WebView2 日志限流：60s 窗口内最多放行 5 条 `tauri_runtime_wry` 记录。
/// 纯计数、不在过滤器内再打日志（避免 logger 重入）。窗口切换存在竞态但
/// 只影响个位数条目，可接受。
fn wry_log_allowed() -> bool {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    static WINDOW_START_MS: AtomicU64 = AtomicU64::new(0);
    static WINDOW_COUNT: AtomicU32 = AtomicU32::new(0);
    const WINDOW_MS: u64 = 60_000;
    const MAX_PER_WINDOW: u32 = 5;

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let start = WINDOW_START_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(start) >= WINDOW_MS {
        WINDOW_START_MS.store(now_ms, Ordering::Relaxed);
        WINDOW_COUNT.store(1, Ordering::Relaxed);
        return true;
    }
    WINDOW_COUNT.fetch_add(1, Ordering::Relaxed) < MAX_PER_WINDOW
}
