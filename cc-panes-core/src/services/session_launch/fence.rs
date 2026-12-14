//! 在途启动的 fencing（docs/123 §5.6，route B S4）：一次启动随身带着派发它的宿主在
//! claim 时捕获的租约 fence。管线在建会话前后各查一次（`LeaseService::holds_fence`，
//! 查库、看的是捕获的 epoch + owner，不是缓存）；建会话之后发现租约已经易主，就关掉
//! 刚建出的会话、不写 running、返回 [`LaunchError::Fenced`]。
//!
//! 为什么放在管线里、随 [`LaunchSpec`] 走，而不是包在派发器外面或挂在 `LaunchEnvironment`
//! 上：
//! - 补偿必须落在「建会话」与「提前挂派发绑定（写 running）」之间，只有管线看得见这个
//!   缝；派发器外层拿到结果时 running 已经写了、标签也已经通告了。
//! - fence 属于某一次派发（job 捕获的 epoch），不属于宿主；环境是宿主级的端口。
//! - 检查和补偿在 core 里只写一份，daemon 宿主（S9）的 `LaunchEnvironment` 不用重做。
//!
//! `enforce = false`（桌面默认，`orchestrator.leaseEnforce` 关）时只记日志，从不拦截。
use super::*;
use crate::models::orchestration_lease::LeaseFence;
use crate::services::LeaseService;

/// 管线因租约易主而放弃启动时写进错误文本（进而写进派发绑定的 `completion_summary`）
/// 的标记。只在「确定没有会话活着」时出现：前检失败（没建），或后检失败且 kill 成功。
/// Shared 恢复见到它（且绑定没有会话）就可以把 claim 放回 pending 重派。
pub const LAUNCH_FENCED_MARKER: &str = "[LAUNCH_FENCED]";
/// 后检失败但 kill 没成功：会话可能还活着，恢复不得据此重派。
pub const LAUNCH_FENCED_UNCLEAN_MARKER: &str = "[LAUNCH_FENCED_UNCLEAN]";

/// 前检还是后检。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceStage {
    BeforeCreate,
    AfterCreate,
}

impl FenceStage {
    pub fn as_str(self) -> &'static str {
        match self {
            FenceStage::BeforeCreate => "before_create",
            FenceStage::AfterCreate => "after_create",
        }
    }
}

/// 一次 fence 检查的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceVerdict {
    Held,
    Lost,
    /// 查不了（数据库错误）。enforce 时按 Lost 处理（fail closed）。
    Unknown(String),
}

/// 一次启动的租约凭证：派发宿主的 [`LeaseService`]、job 捕获的 fence、是否强制。
#[derive(Clone)]
pub struct LaunchFence {
    lease: Arc<LeaseService>,
    fence: LeaseFence,
    enforce: bool,
}

impl std::fmt::Debug for LaunchFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchFence")
            .field("fence", &self.fence)
            .field("enforce", &self.enforce)
            .finish()
    }
}

impl LaunchFence {
    pub fn new(lease: Arc<LeaseService>, fence: LeaseFence, enforce: bool) -> Self {
        Self {
            lease,
            fence,
            enforce,
        }
    }

    pub fn fence(&self) -> &LeaseFence {
        &self.fence
    }

    pub fn epoch(&self) -> i64 {
        self.fence.epoch
    }

    pub fn enforce(&self) -> bool {
        self.enforce
    }

    /// 查库：捕获的 fence 现在是否仍持有租约。阻塞调用。
    pub fn verdict(&self) -> FenceVerdict {
        match self.lease.holds_fence(&self.fence) {
            Ok(true) => FenceVerdict::Held,
            Ok(false) => FenceVerdict::Lost,
            Err(error) => FenceVerdict::Unknown(error.to_string()),
        }
    }

    /// `Ok(())` = 继续；`Err(说明)` = 停下（只在 enforce 时）。不 enforce 时把 enforce
    /// 会做的事记成日志后照常放行。查库在阻塞线程池上跑。
    pub async fn admit(&self, stage: FenceStage) -> std::result::Result<(), String> {
        let fence = self.clone();
        let verdict = tokio::task::spawn_blocking(move || fence.verdict())
            .await
            .unwrap_or_else(|error| FenceVerdict::Unknown(error.to_string()));
        let reason = match verdict {
            FenceVerdict::Held => return Ok(()),
            FenceVerdict::Lost => format!(
                "orchestration lease epoch {} is no longer held by {}",
                self.fence.epoch, self.fence.owner_id
            ),
            FenceVerdict::Unknown(error) => format!(
                "could not confirm orchestration lease epoch {}: {error}",
                self.fence.epoch
            ),
        };
        if self.enforce {
            warn!(stage = stage.as_str(), epoch = self.fence.epoch, %reason, "launch fenced");
            Err(reason)
        } else {
            info!(stage = stage.as_str(), epoch = self.fence.epoch, %reason, "launch fence would have stopped this launch (leaseEnforce off: not blocking)");
            Ok(())
        }
    }
}
