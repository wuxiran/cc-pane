//! 重放缓冲：输出分段、尺寸标记与检查点。

use super::*;

/// attach-existing 时用于重建终端画面的原始 VT 回放缓冲区
pub(super) struct ReplayBuffer {
    pub(super) chunks: VecDeque<String>,
    pub(super) total_bytes: usize,
    pub(super) max_bytes: usize,
    pub(super) buffer_mode: TerminalBufferMode,
    /// checkpoint 世代：创建时生成，daemon 重启 / 会话重建后必不相同，
    /// 用于拒收旧世代照片（评审修订 2 的第四拒收态）。
    pub(super) epoch: u64,
    /// 会话起点以来累计推入的 raw 字节数（seq 记账，只增不减）。
    pub(super) pushed_seq: u64,
    /// 窗口起点 seq：front-drop 丢弃 chunk 时前移被丢字节数。
    /// 不变式：`pushed_seq - window_start_seq == total_bytes`。
    pub(super) window_start_seq: u64,
    /// 前端上传的画面照片（M3b-1 只存不裁剪；锚定裁剪属 M3b-4）。
    pub(super) checkpoint: Option<TerminalCheckpoint>,
    /// PTY 尺寸变更记录（seq = 变更时的 pushed_seq），按 seq 升序。
    /// 保留「≤ window_start_seq 的最后一条」作窗口起点尺寸，更早的随淘汰裁掉。
    pub(super) geometry_marks: VecDeque<GeometryMark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GeometryMark {
    pub(super) seq: u64,
    pub(super) cols: u16,
    pub(super) rows: u16,
}

/// 生成 ReplayBuffer 的 checkpoint epoch：UNIX 毫秒 << 16 | 进程内单调计数低位。
/// 同进程内连续创建（同毫秒）靠低位区分；跨进程（daemon 重启）靠时间戳区分。
pub(super) fn generate_checkpoint_epoch() -> u64 {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let low = COUNTER.fetch_add(1, Ordering::Relaxed) & 0xFFFF;
    (millis << 16) | low
}

/// 读取终端输出的返回类型
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOutput {
    pub session_id: String,
    pub lines: Vec<String>,
    /// True only with an OS wait result, never a hook's synthetic Exited status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<bool>,
    /// True only after a persisted output file was successfully read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<bool>,
}

impl ReplayBuffer {
    pub(super) fn new(max_bytes: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            total_bytes: 0,
            max_bytes,
            buffer_mode: TerminalBufferMode::Normal,
            epoch: generate_checkpoint_epoch(),
            pushed_seq: 0,
            window_start_seq: 0,
            checkpoint: None,
            geometry_marks: VecDeque::new(),
        }
    }

    /// 记录 PTY 尺寸：之后推入的字节按此尺寸渲染。同 seq 的连续 resize 只留最后一次。
    pub(super) fn record_geometry(&mut self, cols: u16, rows: u16) {
        if let Some(last) = self.geometry_marks.back_mut() {
            if last.cols == cols && last.rows == rows {
                return;
            }
            if last.seq == self.pushed_seq {
                last.cols = cols;
                last.rows = rows;
                self.dedupe_last_geometry();
                return;
            }
        }
        self.geometry_marks.push_back(GeometryMark {
            seq: self.pushed_seq,
            cols,
            rows,
        });
    }

    /// 改写末条后若与前一条同尺寸则合并，保持「相邻记录尺寸不同」。
    pub(super) fn dedupe_last_geometry(&mut self) {
        let len = self.geometry_marks.len();
        if len >= 2 {
            let (prev, last) = (self.geometry_marks[len - 2], self.geometry_marks[len - 1]);
            if prev.cols == last.cols && prev.rows == last.rows {
                self.geometry_marks.pop_back();
            }
        }
    }

    /// 窗口起点前移后丢掉已无用的尺寸记录，只留起点处生效的那条。
    pub(super) fn prune_geometry_marks(&mut self) {
        while self.geometry_marks.len() >= 2 && self.geometry_marks[1].seq <= self.window_start_seq
        {
            self.geometry_marks.pop_front();
        }
    }

    /// delta（从 start_seq 起的保留字节拼接串）的起点尺寸与窗口内 resize 点。
    /// offset 按 UTF-16 码元计，直接对应前端 JS 字符串下标。
    pub(super) fn delta_geometry_from(
        &self,
        start_seq: u64,
    ) -> (Option<TerminalGeometry>, Vec<TerminalDeltaResize>) {
        let start = self
            .geometry_marks
            .iter()
            .take_while(|mark| mark.seq <= start_seq)
            .last()
            .map(|mark| TerminalGeometry {
                cols: mark.cols,
                rows: mark.rows,
            });
        let mut pending = self
            .geometry_marks
            .iter()
            .filter(|mark| mark.seq > start_seq)
            .peekable();
        let mut resizes = Vec::new();
        let mut seq = self.window_start_seq;
        let mut offset = 0u64;
        for chunk in &self.chunks {
            while let Some(mark) = pending.next_if(|mark| mark.seq <= seq) {
                resizes.push(TerminalDeltaResize {
                    offset,
                    cols: mark.cols,
                    rows: mark.rows,
                });
            }
            if seq >= start_seq {
                offset += chunk.encode_utf16().count() as u64;
            }
            seq += chunk.len() as u64;
        }
        // 最后一个 chunk 之后的 resize（输出静止期改的尺寸）落在 delta 末尾。
        resizes.extend(pending.map(|mark| TerminalDeltaResize {
            offset,
            cols: mark.cols,
            rows: mark.rows,
        }));
        (start, resizes)
    }

    pub(super) fn push(&mut self, data: &str) {
        if data.is_empty() {
            return;
        }

        self.update_buffer_mode(data);

        let chunk_len = data.len();
        self.chunks.push_back(data.to_string());
        self.total_bytes += chunk_len;
        self.pushed_seq += chunk_len as u64;

        self.evict_front();
    }

    pub(super) fn shrink(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        self.evict_front();
    }

    /// front-drop 淘汰到 max_bytes 以内，同步前移窗口起点并复查照片有效性。
    pub(super) fn evict_front(&mut self) {
        while self.total_bytes > self.max_bytes {
            let Some(front) = self.chunks.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(front.len());
            self.window_start_seq += front.len() as u64;
        }
        self.prune_geometry_marks();
        // 窗口推过锚点 → 照片与保留字节之间出现缝隙，整体作废（宁可截史不可花屏）。
        if self
            .checkpoint
            .as_ref()
            .is_some_and(|cp| cp.anchor_seq < self.window_start_seq)
        {
            self.checkpoint = None;
        }
    }

    /// 存储前端上传的画面照片。校验顺序：too-large → epoch → stale → gap → future。
    /// 本批不裁剪 chunks（锚定裁剪属 M3b-4）。
    pub(super) fn store_checkpoint(&mut self, cp: TerminalCheckpoint) -> StoreCheckpointOutcome {
        if cp.snapshot_ansi.len() > CHECKPOINT_SNAPSHOT_MAX_BYTES {
            return StoreCheckpointOutcome::RejectedTooLarge;
        }
        if cp.checkpoint_epoch != self.epoch {
            return StoreCheckpointOutcome::RejectedEpochMismatch;
        }
        if self
            .checkpoint
            .as_ref()
            .is_some_and(|existing| cp.anchor_seq <= existing.anchor_seq)
        {
            return StoreCheckpointOutcome::RejectedStaleAnchor;
        }
        if cp.anchor_seq < self.window_start_seq {
            return StoreCheckpointOutcome::RejectedAnchorGap;
        }
        if cp.anchor_seq > self.pushed_seq {
            return StoreCheckpointOutcome::RejectedFutureAnchor;
        }
        let anchor_seq = cp.anchor_seq;
        self.checkpoint = Some(cp);
        if CHECKPOINT_ANCHORING_ENABLED {
            // 锚定裁剪（M3b-4）：photo 已涵盖 anchor 之前全部字节的渲染效果，
            // 裁掉它们即把窗口语义从「会话起点 8MB」换成「photo + delta」。
            // 只裁整段（anchor 必落 chunk 边界，「丢弃只能整段」不变式无痛）。
            self.trim_before_anchor(anchor_seq);
        }
        StoreCheckpointOutcome::Accepted { anchor_seq }
    }

    /// 裁掉「整段位于 anchor 之前」的 chunks（起点 seq 与终点 seq 都 ≤ anchor）。
    /// 与 evict_front 的容量淘汰共用 window_start_seq 记账；不会裁过 anchor，
    /// 照片经本函数永不失效。
    pub(super) fn trim_before_anchor(&mut self, anchor_seq: u64) {
        while let Some(front) = self.chunks.front() {
            let front_end = self.window_start_seq + front.len() as u64;
            if front_end > anchor_seq {
                break;
            }
            let front = self.chunks.pop_front().expect("front checked above");
            self.total_bytes = self.total_bytes.saturating_sub(front.len());
            self.window_start_seq += front.len() as u64;
        }
        self.prune_geometry_marks();
        debug_assert!(
            self.checkpoint
                .as_ref()
                .is_none_or(|cp| cp.anchor_seq >= self.window_start_seq),
            "trim_before_anchor must never invalidate the checkpoint"
        );
    }

    /// 是否需要催前端补拍：有效照片存在且 anchor 之后已积累超过阈值的新字节。
    /// **无照片（或照片已失效）不催**——首拍由前端边沿触发（M3b-2 补拍语义）。
    pub(super) fn needs_checkpoint(&self, threshold_bytes: u64) -> bool {
        match self.checkpoint.as_ref() {
            Some(cp)
                if cp.checkpoint_epoch == self.epoch && cp.anchor_seq >= self.window_start_seq =>
            {
                self.pushed_seq.saturating_sub(cp.anchor_seq) > threshold_bytes
            }
            _ => false,
        }
    }

    /// 结构化恢复快照：有效照片时 photo + anchor 之后的保留字节作 delta；
    /// 无照片或已失效时 checkpoint: None + delta = 全窗口拼接（等价 snapshot().data）。
    pub(super) fn recovery_snapshot(&self) -> TerminalRecoverySnapshot {
        let valid_checkpoint = self.checkpoint.as_ref().filter(|cp| {
            cp.checkpoint_epoch == self.epoch && cp.anchor_seq >= self.window_start_seq
        });
        let (checkpoint, delta, delta_start_seq) = match valid_checkpoint {
            Some(cp) => (
                Some(cp.clone()),
                self.concat_chunks_from(cp.anchor_seq),
                cp.anchor_seq,
            ),
            None => (None, self.snapshot().data, self.window_start_seq),
        };
        let (delta_geometry, delta_resizes) = self.delta_geometry_from(delta_start_seq);
        TerminalRecoverySnapshot {
            checkpoint,
            delta,
            buffer_mode: self.buffer_mode,
            end_seq: self.pushed_seq,
            checkpoint_epoch: self.epoch,
            delta_geometry,
            delta_resizes,
        }
    }

    /// 按序拼接「起点 seq ≥ anchor」的 chunk。push 以 chunk 为单位、seq 按 chunk
    /// 累加，前端见到的任何 endSeq 必落 chunk 边界；anchor 落在 chunk 中间理论
    /// 不该发生，按保守整段包含（重复优于丢字）并在 debug_assert 里抓。
    pub(super) fn concat_chunks_from(&self, anchor_seq: u64) -> String {
        let mut seq = self.window_start_seq;
        let mut delta = String::new();
        for chunk in &self.chunks {
            let end = seq + chunk.len() as u64;
            if seq >= anchor_seq {
                delta.push_str(chunk);
            } else if end > anchor_seq {
                debug_assert!(
                    false,
                    "checkpoint anchor {anchor_seq} fell inside a chunk [{seq}, {end})"
                );
                delta.push_str(chunk);
            }
            seq = end;
        }
        delta
    }

    pub(super) fn snapshot(&self) -> TerminalReplaySnapshot {
        // 锚定裁剪后（M3b-4）旧端点必须仍返回完整画面：photo + 保留字节拼接串。
        // 两张照片之间拼接串保持前缀增长；photo rebase 时轮询差分走一次
        // desync（M3b-0 已修好该路）。未裁剪 / 无照片时行为逐字节等于旧实现。
        let photo = self
            .checkpoint
            .as_ref()
            .filter(|cp| {
                CHECKPOINT_ANCHORING_ENABLED
                    && cp.checkpoint_epoch == self.epoch
                    && cp.anchor_seq >= self.window_start_seq
            })
            .map(|cp| cp.snapshot_ansi.as_str())
            .unwrap_or("");
        let mut data = String::with_capacity(photo.len() + self.total_bytes);
        data.push_str(photo);
        for chunk in &self.chunks {
            data.push_str(chunk);
        }
        TerminalReplaySnapshot {
            data,
            buffer_mode: self.buffer_mode,
        }
    }

    pub(super) fn update_buffer_mode(&mut self, data: &str) {
        let bytes = data.as_bytes();
        let mut i = 0;
        while i + 4 < bytes.len() {
            if bytes[i] == 0x1b && bytes[i + 1] == b'[' && bytes[i + 2] == b'?' {
                let mut j = i + 3;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j >= bytes.len() {
                    break;
                }

                let code = &data[i + 3..j];
                let action = bytes[j];
                let is_alt_screen = matches!(code, "47" | "1047" | "1049");
                if is_alt_screen {
                    match action {
                        b'h' => self.buffer_mode = TerminalBufferMode::Alternate,
                        b'l' => self.buffer_mode = TerminalBufferMode::Normal,
                        _ => {}
                    }
                }
                i = j;
            }
            i += 1;
        }
    }
}

pub(super) struct DeadBufferEntry {
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) replay_buffer: Arc<Mutex<ReplayBuffer>>,
    pub(super) created_at: Instant,
    pub(super) exit_code: Arc<Mutex<Option<i32>>>,
    pub(super) pid: Option<u32>,
    pub(super) last_output_at: u64,
}

/// resume 会话退出时，这次的输出是否不该落盘成冷重放用的 `.output`。
///
/// - 明确的「目标不存在」（Claude `No conversation found` 等）：整段输出就是报错，
///   一律不重放。
/// - 其他错误特征只在很快退出时才算失败启动：用户正常对话过一阵、输出里恰好有
///   "error" 再退出，那份画面仍值得重放。
pub(crate) fn should_suppress_cold_replay(
    matched_pattern: Option<&str>,
    elapsed: std::time::Duration,
) -> bool {
    match matched_pattern {
        Some("no conversation found" | "session not found") => true,
        Some(_) => elapsed < std::time::Duration::from_secs(15),
        None => false,
    }
}

pub(super) const LIVE_OUTPUT_MAX_LINES: usize = 20_000;

pub(super) const LIVE_OUTPUT_MAX_BYTES: usize = 20 * 1024 * 1024;

pub(super) const LIVE_REPLAY_MAX_BYTES: usize = 8 * 1024 * 1024;

/// replay 环形缓冲的**地板**。上限随用户 scrollback 缩放（见
/// `live_replay_max_bytes`），但不低于这个值——低于一屏历史的重放没有意义。
pub(super) const LIVE_REPLAY_MIN_BYTES: usize = LIVE_REPLAY_MAX_BYTES;

/// 每行 scrollback 折算的字节数：80 列文本 + 转义序列开销的经验值。
/// 上限是**内存界**而非精确的保留量承诺（照 Orca `terminal-scrollback-policy.ts:36-44`）。
pub(super) const REPLAY_BYTES_PER_SCROLLBACK_ROW: usize = 120;

/// 按用户的 scrollback 设置算 replay 上限。
///
/// 固定 8MB 的问题：把 scrollback 调到 50k 行的用户，其 replay 窗口装不下他本该
/// 保留的历史，attach/desync 重建时白白截史。取 `max(地板, rows × 120)` 让上限
/// 跟着设置走。
pub(super) fn live_replay_max_bytes(scrollback_rows: u32) -> usize {
    LIVE_REPLAY_MIN_BYTES.max(scrollback_rows as usize * REPLAY_BYTES_PER_SCROLLBACK_ROW)
}

/// M3b-4 锚定开关：照片被接受后裁掉 anchor 之前的 chunks（内存从「会话起点
/// 8MB 环」变「照片 + 照片之后的 delta」）。
///
/// **回退语义（评审修订 4，诚实版）**：翻回 false 只保证「新照片停止触发
/// 裁剪 + 恢复路径回落」；已被裁剪的会话历史不可恢复——那些会话接受
/// scrollback 深度损失（画面完整性不受影响：photo 涵盖被裁剪字节的渲染
/// 效果）。不承诺无损热回退。
pub(super) const CHECKPOINT_ANCHORING_ENABLED: bool = true;

/// 前端上传照片（snapshot_ansi）的体积上限，超过即拒收。
pub(super) const CHECKPOINT_SNAPSHOT_MAX_BYTES: usize = 8 * 1024 * 1024;

pub(super) const DEAD_OUTPUT_MAX_LINES: usize = 20_000;

pub(super) const DEAD_OUTPUT_MAX_BYTES: usize = 10 * 1024 * 1024;

pub(super) const DEAD_REPLAY_MAX_BYTES: usize = 4 * 1024 * 1024;
