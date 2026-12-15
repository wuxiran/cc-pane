//! daemon 的编排监听（docs/123 §3.2 第 1 条）：固定端口、编排 token，与 daemon 私有 API
//! 的监听（随机端口、daemon token）**分开**，编排 token 拿不到 daemon API 的任何权限。
//!
//! 监听上挂的是任期工具面（`surface::TermSurface`，S8b-1）：crate 的 `build_router`，在本任期
//! 专用的 runtime 上 serve。S8a 的占位路由（一律 `503 NOT_YET_IN_DAEMON_HOST`）已被策略表
//! （`policy::DaemonSurfacePolicy`）取代：两个错误码现在用 crate 的常量，与桌面共用。

use std::net::SocketAddr;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use axum::Router;
use parking_lot::Mutex;
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tracing::{info, warn};

#[cfg(test)]
pub use cc_panes_orchestrator::service::host_surface::{
    NOT_YET_IN_DAEMON_HOST, ORCHESTRATOR_HANDOVER,
};

/// 测试不得绑定的端口：release / dev 编排固定端口、cc-panes-web。
#[cfg(test)]
pub const PRODUCTION_PORTS: [u16; 3] = [47821, 47822, 18080];

/// 绑定。**不回退 `:0`**：端口来自桌面显式传入的 `--orchestrator-port`（测试除外）。
///
/// 用 std 绑定再交给 tokio：std 在 Windows 上建 socket 时带 `WSA_FLAG_NO_HANDLE_INHERIT`，
/// daemon 拉起的 PTY 子进程不会继承这个监听句柄（桌面 `bind_non_inheritable_listener`
/// 修过的同一类问题）。
pub fn bind(host: &str, port: u16) -> Result<tokio::net::TcpListener, String> {
    // docs/123 §8.4.6：测试绝不能碰用户真实在用的端口（release / dev 编排、cc-panes-web）。
    #[cfg(test)]
    assert!(
        !PRODUCTION_PORTS.contains(&port),
        "a test tried to bind the production port {port}; use a reserved ephemeral port"
    );
    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .map_err(|error| format!("invalid orchestrator listen address {host}:{port}: {error}"))?;
    let listener = std::net::TcpListener::bind(addr)
        .map_err(|error| format!("cannot bind orchestrator port {host}:{port}: {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("cannot make orchestrator listener non-blocking: {error}"))?;
    tokio::net::TcpListener::from_std(listener)
        .map_err(|error| format!("cannot register orchestrator listener: {error}"))
}

/// accept 与各连接都跑在任期 runtime 上。supervisor 必须能在所有 worker 都被同步读
/// 占住时收回端口，不依赖 accept 任务被调度。锁只跨一次非阻塞 poll，不跨 await。
#[derive(Clone)]
struct TermListener(Arc<Mutex<Option<TcpListener>>>);

impl axum::serve::Listener for TermListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            let result = std::future::poll_fn(|cx| match self.0.lock().as_ref() {
                Some(listener) => listener.poll_accept(cx),
                // stop 同时触发 graceful shutdown，axum 会取消这个 accept。
                None => Poll::Pending,
            })
            .await;
            match result {
                Ok(connection) => return connection,
                Err(error) => {
                    use std::io::ErrorKind::*;
                    if !matches!(
                        error.kind(),
                        ConnectionRefused | ConnectionAborted | ConnectionReset
                    ) {
                        warn!(%error, "[orchestrator-host] accept failed; retrying");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.0
            .lock()
            .as_ref()
            .ok_or(std::io::ErrorKind::NotConnected)?
            .local_addr()
    }
}

/// 正在 serve 的编排监听。
pub struct ServeHandle {
    listener: TermListener,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ServeHandle {
    /// 在 `runtime`（本任期 runtime）上 serve：连接任务都落在它上面，任期结束关 runtime
    /// 时一起收掉。
    pub fn spawn_on(
        runtime: &Handle,
        listener: tokio::net::TcpListener,
        router: Router,
    ) -> std::io::Result<Self> {
        let port = listener.local_addr()?.port();
        let (stop, stop_rx) = oneshot::channel::<()>();
        let listener = TermListener(Arc::new(Mutex::new(Some(listener))));
        let accepting = listener.clone();
        let task = runtime.spawn(async move {
            let result = axum::serve(accepting, router)
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                })
                .await;
            if let Err(error) = result {
                warn!(%error, "[orchestrator-host] listener stopped with an error");
            }
        });
        info!(port, "[orchestrator-host] orchestrator listener serving");
        Ok(Self {
            listener,
            stop,
            task,
        })
    }

    /// 服务器自己停了（出错）。
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// 先释放监听 socket，再给 axum 一段优雅关闭时间。超时后不等 abort 完成，
    /// 卡住的 worker 由 TermSurface 统一限时等待。
    pub async fn stop(mut self, deadline: Duration) {
        self.listener.0.lock().take();
        let _ = self.stop.send(());
        if tokio::time::timeout(deadline, &mut self.task)
            .await
            .is_err()
        {
            warn!("[orchestrator-host] listener did not stop gracefully in time; aborting");
            self.task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "production port")]
    fn binding_a_production_port_in_a_test_panics() {
        let _ = bind("127.0.0.1", PRODUCTION_PORTS[0]);
    }

    #[test]
    fn the_production_ports_are_the_ones_users_run() {
        assert!(PRODUCTION_PORTS
            .contains(&cc_panes_core::utils::orchestrator_manifest::ORCHESTRATOR_FIXED_PORT));
    }
}
