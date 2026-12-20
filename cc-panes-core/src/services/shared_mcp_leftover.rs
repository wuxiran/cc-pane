//! 启动共享 server 前，回收上次留下、还占着端口的同一个 server。
//!
//! 旧版本只杀直接子进程（npx / ssh 那一层），真正监听端口的 mcp-proxy 和 MCP server
//! 会成孤儿；宿主崩溃或被强杀时也一样。新宿主再起同一个 server 就撞端口，连重启三次后放弃。
//!
//! 只认「我们自己会拼出的那条命令」：监听进程的完整命令行必须和这个 server 的启动方式
//! 一字不差（mcp-proxy 模式比 `mcp-proxy --port <端口> -- <命令> <参数>`，native-http
//! 比 `<命令> <参数>`）。用户自己开的同端口进程（比如手动建的 SSH 隧道）参数不同，不碰。
//!
//! Windows 不需要：子进程挂在 Job Object 上，宿主怎么退出都会被系统整树回收。
use crate::models::shared_mcp::{BridgeMode, SharedMcpServerConfig};

/// 这条命令行是不是我们为 `config` 启动的那个 server（监听端口的那一层）。
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn is_our_listener(cmdline: &str, config: &SharedMcpServerConfig) -> bool {
    let cmdline = cmdline.trim();
    let target = std::iter::once(config.command.as_str())
        .chain(config.args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    match config.bridge_mode {
        BridgeMode::NativeHttp => cmdline == target,
        BridgeMode::McpProxy => {
            let tail = format!("mcp-proxy --port {} -- {}", config.port, target);
            cmdline.strip_suffix(tail.as_str()).is_some_and(|head| {
                // `node /…/.bin/mcp-proxy …` 或 `mcp-proxy …`：前面只能是路径分隔或空白
                head.is_empty() || head.ends_with('/') || head.ends_with(' ')
            })
        }
    }
}

#[cfg(unix)]
pub(super) fn reclaim(name: &str, config: &SharedMcpServerConfig) {
    for pid in unix::listeners(config.port) {
        let Some(cmdline) = unix::cmdline(pid) else {
            continue;
        };
        if !is_our_listener(&cmdline, config) {
            tracing::warn!(
                "[shared-mcp] port {} for '{}' is held by another process (pid={}); leaving it alone",
                config.port,
                name,
                pid
            );
            continue;
        }
        let killed = unix::terminate_tree(pid);
        tracing::info!(
            "[shared-mcp] Reclaimed leftover '{}' on port {} (pid={}, {} processes)",
            name,
            config.port,
            pid,
            killed
        );
    }
}

#[cfg(not(unix))]
pub(super) fn reclaim(_name: &str, _config: &SharedMcpServerConfig) {}

#[cfg(unix)]
mod unix {
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// 监听这个端口的进程。没有 lsof 的系统上返回空（照旧撞端口，不会误杀）。
    pub fn listeners(port: u16) -> Vec<u32> {
        let Ok(out) = Command::new("lsof")
            .args(["-nP", "-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
            .output()
        else {
            return Vec::new();
        };
        let own = std::process::id();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| line.trim().parse::<u32>().ok())
            .filter(|&pid| pid > 1 && pid != own)
            .collect()
    }

    pub fn cmdline(pid: u32) -> Option<String> {
        let out = Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// `root` 和它的全部后代（按父进程号往下找）。
    fn tree(root: u32) -> Vec<u32> {
        let Ok(out) = Command::new("ps").args(["-axo", "pid=,ppid="]).output() else {
            return vec![root];
        };
        let pairs: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut it = line.split_whitespace();
                Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
            })
            .collect();
        super::descendants(root, &pairs)
    }

    fn alive(pid: u32) -> bool {
        // SAFETY: signal 0 only checks existence/permission.
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    fn signal(pids: &[u32], sig: i32) {
        for &pid in pids {
            // SAFETY: plain kill(2) on pids we verified as our own leftover tree.
            unsafe {
                libc::kill(pid as i32, sig);
            }
        }
    }

    /// 先 SIGTERM 整棵树，2 秒内没退干净再 SIGKILL。返回涉及的进程数。
    pub fn terminate_tree(root: u32) -> usize {
        let pids = tree(root);
        signal(&pids, libc::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && pids.iter().any(|&pid| alive(pid)) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let rest: Vec<u32> = pids.iter().copied().filter(|&pid| alive(pid)).collect();
        signal(&rest, libc::SIGKILL);
        pids.len()
    }
}

/// 从 (pid, ppid) 表里找出 `root` 和它的全部后代，root 在最前。
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn descendants(root: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        for &(pid, ppid) in pairs {
            if ppid == parent && pid != parent && !out.contains(&pid) {
                out.push(pid);
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
#[path = "shared_mcp_leftover_tests.rs"]
mod tests;
