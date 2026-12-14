//! Write + publish for `TaskBindingService` (docs/123 S3).
//!
//! Every writer that publishes goes through [`TaskBindingService::write_and_publish`]:
//! 1. take `publish_order` (process-local);
//! 2. run the read-modify-write in one `BEGIN IMMEDIATE` transaction;
//! 3. append the resulting events / observer calls to the outbox, still holding
//!    `publish_order`, so the outbox order is this process's commit order;
//! 4. release `publish_order`, then drain the outbox.
//!
//! Callbacks (emitter, terminal and unreported-exit observers) run during the drain
//! with no service lock held. One thread drains at a time, in FIFO order. A callback
//! that writes back into the service does not deadlock: its publications are
//! appended and delivered by the same drain right after the current callback, so
//! they still follow commit order. Such a nested call returns before its own
//! publications are delivered.
//!
//! `publish_order` only orders publications. Correctness of the read-modify-write
//! itself (previous values, notify once, report revisions) comes from the SQL
//! transaction and holds across processes.
use super::{TaskBindingChangeOp, TaskBindingService};
use crate::models::task_binding::TaskBinding;
use crate::repository::BindingTx;
use crate::utils::error::AppResult;
use std::collections::VecDeque;
use std::sync::{MutexGuard, TryLockError};

pub(super) enum Publication {
    Changed {
        op: TaskBindingChangeOp,
        id: String,
        binding: Option<TaskBinding>,
    },
    /// Terminal observer; it filters on parent and terminal status itself.
    Terminal(TaskBinding),
    UnreportedExit(TaskBinding),
}

/// Publications collected inside a write transaction.
#[derive(Default)]
pub(super) struct Publications(Vec<Publication>);

impl Publications {
    pub(super) fn changed(&mut self, op: TaskBindingChangeOp, binding: &TaskBinding) {
        self.0.push(Publication::Changed {
            op,
            id: binding.id.clone(),
            binding: Some(binding.clone()),
        });
    }

    pub(super) fn deleted(&mut self, id: &str) {
        self.0.push(Publication::Changed {
            op: TaskBindingChangeOp::Delete,
            id: id.to_string(),
            binding: None,
        });
    }

    /// An updated row: optional `update` event, then the terminal observer.
    pub(super) fn updated(&mut self, binding: &TaskBinding, emit: bool) {
        if emit {
            self.changed(TaskBindingChangeOp::Update, binding);
        }
        self.0.push(Publication::Terminal(binding.clone()));
    }

    pub(super) fn unreported_exit(&mut self, binding: &TaskBinding) {
        self.0.push(Publication::UnreportedExit(binding.clone()));
    }
}

#[derive(Default)]
pub(super) struct Outbox(parking_lot::Mutex<OutboxState>);

#[derive(Default)]
struct OutboxState {
    queue: VecDeque<Publication>,
    draining: bool,
}

/// Clears `draining` if a callback panics, so later writers can drain again.
struct DrainReset<'a> {
    outbox: &'a Outbox,
    armed: bool,
}

impl Drop for DrainReset<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.outbox.0.lock().draining = false;
        }
    }
}

impl TaskBindingService {
    pub(super) fn write_and_publish<T>(
        &self,
        work: impl FnOnce(&BindingTx<'_>, &mut Publications) -> AppResult<T>,
    ) -> AppResult<T> {
        #[cfg(test)]
        self.test_hooks.fire(test_hooks::Hook::BeforeTx);
        let out = {
            let _order = self.publish_order_guard();
            let mut publications = Publications::default();
            let out = self.repo.write_tx(|tx| work(tx, &mut publications))?;
            #[cfg(test)]
            self.test_hooks.fire(test_hooks::Hook::AfterCommit);
            self.outbox.0.lock().queue.extend(publications.0);
            out
        };
        self.drain_outbox();
        Ok(out)
    }

    fn publish_order_guard(&self) -> MutexGuard<'_, ()> {
        match self.publish_order.try_lock() {
            Ok(guard) => return guard,
            Err(TryLockError::Poisoned(error)) => return error.into_inner(),
            Err(TryLockError::WouldBlock) => {}
        }
        #[cfg(test)]
        self.test_hooks.fire(test_hooks::Hook::OrderContended);
        self.publish_order
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn drain_outbox(&self) {
        {
            let mut state = self.outbox.0.lock();
            if state.draining {
                return;
            }
            state.draining = true;
        }
        let mut reset = DrainReset {
            outbox: &self.outbox,
            armed: true,
        };
        loop {
            let next = {
                let mut state = self.outbox.0.lock();
                let next = state.queue.pop_front();
                if next.is_none() {
                    // Cleared under the same lock as the empty check, so a writer
                    // that appends after this point drains its own publications.
                    state.draining = false;
                    reset.armed = false;
                }
                next
            };
            let Some(publication) = next else {
                return;
            };
            self.deliver(publication);
        }
    }

    fn deliver(&self, publication: Publication) {
        match publication {
            Publication::Changed { op, id, binding } => {
                self.emit_changed(op, &id, binding.as_ref())
            }
            Publication::Terminal(binding) => self.notify_terminal_observer(&binding),
            Publication::UnreportedExit(binding) => {
                let observers: Vec<_> = self
                    .unreported_exit_observers
                    .read()
                    .values()
                    .cloned()
                    .collect();
                for observer in observers {
                    observer(&binding);
                }
            }
        }
    }
}

/// Test-only interleaving points; each hook fires once and is then cleared.
#[cfg(test)]
pub(super) mod test_hooks {
    use std::collections::HashMap;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub(crate) enum Hook {
        /// Before `publish_order` and the write transaction.
        BeforeTx,
        /// After the write transaction committed, before its publications are queued.
        AfterCommit,
        /// `publish_order` is held by another writer; fired before blocking on it.
        OrderContended,
    }

    type Callback = Box<dyn FnOnce() + Send>;

    #[derive(Default)]
    pub(crate) struct TestHooks(parking_lot::Mutex<HashMap<Hook, Callback>>);

    impl TestHooks {
        pub(crate) fn set(&self, hook: Hook, callback: impl FnOnce() + Send + 'static) {
            self.0.lock().insert(hook, Box::new(callback));
        }

        pub(super) fn fire(&self, hook: Hook) {
            let callback = self.0.lock().remove(&hook);
            if let Some(callback) = callback {
                callback();
            }
        }
    }
}
