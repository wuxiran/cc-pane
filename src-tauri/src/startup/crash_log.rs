//! panic 落盘：写 crash.log 后再走默认 hook。

pub(super) fn install_panic_hook() {
    use std::io::Write as _;
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // 写入 crash.log
        let crash_dir = crate::utils::app_config_dir();
        let _ = std::fs::create_dir_all(&crash_dir);
        let crash_log = crash_dir.join("crash.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_log)
        {
            let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
            let thread = std::thread::current();
            let _ = writeln!(f, "[{timestamp}] PANIC: {info}");
            let _ = writeln!(
                f,
                "runtime: version={} pid={} thread={:?} name={:?} os={} arch={} debug={}",
                env!("CARGO_PKG_VERSION"),
                std::process::id(),
                thread.id(),
                thread.name(),
                std::env::consts::OS,
                std::env::consts::ARCH,
                cfg!(debug_assertions)
            );
            let _ = writeln!(
                f,
                "executable={:?}; retain the matching release PDB/debug symbols to resolve frames",
                std::env::current_exe()
            );
            let bt = std::backtrace::Backtrace::force_capture();
            let _ = writeln!(f, "{bt}");
        }
        // 调用默认 hook（打印到 stderr）
        default_hook(info);
    }));
}
