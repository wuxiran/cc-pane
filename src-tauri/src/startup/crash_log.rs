//! panic 落盘：写 crash.log 后再走默认 hook。
//!
//! Windows 发布包不带 PDB，上面的栈在用户机器上只有 `<unknown>`。所以再记一段每帧所在的
//! 模块和相对偏移（RVA），拿发版附件里同版本的 `*_windows-*-symbols.zip` 就能还原，
//! 步骤见 docs/125-windows-crash-symbols.md。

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
            #[cfg(windows)]
            write_module_offsets(&mut f);
        }
        // 调用默认 hook（打印到 stderr）
        default_hook(info);
    }));
}

/// 一帧最多记这么多，panic 栈正常远小于它；防止异常深的递归把 crash.log 撑爆。
#[cfg(any(windows, test))]
const MAX_RAW_FRAMES: usize = 128;

/// 一行「模块 + 相对偏移」。拿不到模块时只给绝对地址，至少能看出落在哪个 DLL 范围。
#[cfg(any(windows, test))]
fn format_raw_frame(index: usize, ip: usize, module: Option<(usize, &str)>) -> String {
    match module {
        Some((base, name)) if ip >= base => {
            format!("  #{index:03} {name}+0x{:x} (ip=0x{ip:x})", ip - base)
        }
        _ => format!("  #{index:03} ? (ip=0x{ip:x})"),
    }
}

#[cfg(windows)]
fn write_module_offsets(f: &mut std::fs::File) {
    use std::io::Write as _;
    let mut lines = Vec::new();
    backtrace::trace(|frame| {
        let ip = frame.ip() as usize;
        let base = frame.module_base_address().map(|b| b as usize);
        let name = base.and_then(module_file_name);
        let module = base.zip(name.as_deref());
        lines.push(format_raw_frame(lines.len(), ip, module));
        lines.len() < MAX_RAW_FRAMES
    });
    let _ = writeln!(f, "module offsets (resolve with the release symbols zip):");
    for line in lines {
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(windows)]
fn module_file_name(base: usize) -> Option<String> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    let mut buf = [0u16; 1024];
    // SAFETY: base 来自当前进程里正在执行的帧所属模块，panic 期间它不会被卸载。
    let len = unsafe { GetModuleFileNameW(Some(HMODULE(base as *mut _)), &mut buf) } as usize;
    if len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len]);
    Some(path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string())
}

#[cfg(test)]
#[path = "crash_log_tests.rs"]
mod tests;
