/// 进程是否还在。Unix 发 0 号信号；Windows 打开进程句柄看退出码。
///
/// 判不清时一律当作还在（权限不足等）：误判「还在」的代价是多等一会儿，
/// 误判「已退出」会抢走别人正持有的锁。
pub(crate) fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill(pid, 0) 只做存在性探测，不投递信号。
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        /// `GetExitCodeProcess` 对仍在运行的进程返回的 STILL_ACTIVE (259)。
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: 只查询、不修改目标进程；句柄在本块内关闭。
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(handle) => {
                    let mut code = 0u32;
                    let queried = GetExitCodeProcess(handle, &mut code).is_ok();
                    let _ = CloseHandle(handle);
                    !queried || code == STILL_ACTIVE
                }
                // 不存在的 pid 报 ERROR_INVALID_PARAMETER；其余（如拒绝访问）说明它在。
                Err(error) => error.code() != ERROR_INVALID_PARAMETER.to_hresult(),
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}
