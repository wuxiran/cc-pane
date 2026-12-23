//! SSH 密码提示自动应答（原 output_reader 内联逻辑）。
//!
//! 应答直接走 writer_tx，**不经过会话输入互斥锁**（input_mutexes），与内联时代一致：
//! 读线程上不能去等一把可能被用户输入长时间持有的锁。

use super::host::{ObserverCtx, OutputObserver};
use super::*;

pub(super) struct SshAuthObserver {
    runtime: Arc<Mutex<SshAuthRuntime>>,
    writer_tx: mpsc::SyncSender<WriterCommand>,
    /// `on_chunk` 归一化好的文本，`after_send` 再并入提示缓冲。归一化是纯函数，
    /// 提前算不改变任何可观察行为；chunk 本身此时已移交合批线程。
    pending_prompt: Option<String>,
}

impl SshAuthObserver {
    pub(super) fn new(
        runtime: Arc<Mutex<SshAuthRuntime>>,
        writer_tx: mpsc::SyncSender<WriterCommand>,
    ) -> Self {
        Self {
            runtime,
            writer_tx,
            pending_prompt: None,
        }
    }
}

/// 把新文本并入提示缓冲（保留末尾 ~512B），返回最后一行。
fn append_prompt_text(runtime: &mut SshAuthRuntime, normalized_prompt: &str) -> Option<String> {
    runtime.prompt_buffer.push_str(normalized_prompt);
    if runtime.prompt_buffer.len() > 512 {
        // keep_from 是字节偏移；SSH MOTD/中文 banner 含多字节
        // 字符时可能落在字符中间，drain 非字符边界会 panic
        // 并毒化本锁。向后对齐到最近的字符边界（最多多丢 3B）。
        let mut keep_from = runtime.prompt_buffer.len() - 512;
        while keep_from < runtime.prompt_buffer.len()
            && !runtime.prompt_buffer.is_char_boundary(keep_from)
        {
            keep_from += 1;
        }
        runtime.prompt_buffer.drain(..keep_from);
    }
    runtime
        .prompt_buffer
        .rsplit('\n')
        .next()
        .map(|line| line.trim_end().to_string())
}

impl OutputObserver for SshAuthObserver {
    fn name(&self) -> &'static str {
        "SshAuthObserver"
    }

    fn on_chunk(&mut self, _ctx: &ObserverCtx<'_>, text: &str) {
        self.pending_prompt = Some(normalize_prompt_text(text));
    }

    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {
        let Some(normalized_prompt) = self.pending_prompt.take() else {
            return;
        };
        let Ok(mut runtime) = self.runtime.lock() else {
            return;
        };
        let Some(last_line) = append_prompt_text(&mut runtime, &normalized_prompt) else {
            return;
        };
        if !runtime.auto_response_sent && looks_like_ssh_password_prompt(&last_line) {
            let password = ssh_password_response(&runtime.saved_password);
            if write_via_writer_tx(&self.writer_tx, password).is_ok() {
                runtime.auto_response_sent = true;
                runtime.prompt_buffer.clear();
            }
        }
    }
}

#[cfg(test)]
#[path = "ssh_auth_observer_tests.rs"]
mod tests;
