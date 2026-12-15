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

/// Display head of a host's refusal to create a launch's session because its
/// orchestration term is draining or has ended (docs/123 §3.3). The refusal
/// happens before anything is created, so an enforced workflow launch reports it
/// as a clean `before_create` fence and recovery re-dispatches the task instead
/// of failing it.
pub const HANDOVER_REFUSED_BEFORE_CREATE: &str =
    "[ORCHESTRATOR_HANDOVER] launch refused before create:";

/// The retryable `ORCHESTRATOR_HANDOVER` error a hosting backend returns when it
/// refuses a launch before creating any session. Its `Display` starts with
/// [`HANDOVER_REFUSED_BEFORE_CREATE`].
pub fn handover_refused_before_create(detail: &str) -> crate::utils::AppError {
    crate::utils::AppError::coded(
        "ORCHESTRATOR_HANDOVER",
        format!("launch refused before create: {detail}"),
    )
}

/// How long a fenced launch waits for its killed session's exit to be observed
/// before calling the compensation unclean (docs/123 S4 review, MUST-FIX 2).
pub const FENCED_KILL_CONFIRM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Canonical head of a clean fenced-launch error: `[LAUNCH_FENCED] epoch=<E> `.
/// The epoch is the lease epoch the launch was dispatched under, so recovery
/// can tie the evidence to the claim's recorded `launch_epoch`.
pub fn launch_fenced_head(epoch: i64) -> String {
    format!("{LAUNCH_FENCED_MARKER} epoch={epoch} ")
}

/// The lease epoch of a *clean* fenced-launch error (no session survives), or
/// `None`. Accepts only the canonical head at the very start, optionally after
/// the MCP `错误: ` prefix; the unclean marker and free text containing the
/// marker do not match.
pub fn clean_fenced_launch_epoch(summary: &str) -> Option<i64> {
    match fenced_launch_head(summary)? {
        (epoch, true) => Some(epoch),
        (_, false) => None,
    }
}

/// `(epoch, clean)` of a canonical fenced-launch head (clean `[LAUNCH_FENCED]`
/// or unclean `[LAUNCH_FENCED_UNCLEAN]`, then ` epoch=<digits> `), at the very
/// start, optionally after the MCP `错误: ` prefix.
pub fn fenced_launch_head(summary: &str) -> Option<(i64, bool)> {
    let text = summary.strip_prefix("错误: ").unwrap_or(summary);
    let (rest, clean) = match text.strip_prefix(LAUNCH_FENCED_MARKER) {
        Some(rest) => (rest, true),
        None => (text.strip_prefix(LAUNCH_FENCED_UNCLEAN_MARKER)?, false),
    };
    let (digits, tail) = rest.strip_prefix(" epoch=")?.split_once(' ')?;
    if tail.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, clean))
}

/// 前检还是后检。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceStage {
    BeforeCreate,
    /// The session exists; its deferred prompt is about to be pasted.
    BeforePaste,
    /// Paste readiness timed out; a second session is about to be created.
    BeforeRetry,
    AfterCreate,
}

impl FenceStage {
    pub fn as_str(self) -> &'static str {
        match self {
            FenceStage::BeforeCreate => "before_create",
            FenceStage::BeforePaste => "before_paste",
            FenceStage::BeforeRetry => "before_retry",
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

/// `leaseEnforce` off: the fence is only observed, after the dispatch binding is
/// attached, on a detached task, so nothing waits between create and attach
/// (docs/123 S4 review, MUST-FIX 1).
pub fn observe_unenforced_fence(fence: LaunchFence) {
    debug_assert!(!fence.enforce());
    tokio::spawn(async move {
        let _ = fence.admit(FenceStage::AfterCreate).await;
    });
}
