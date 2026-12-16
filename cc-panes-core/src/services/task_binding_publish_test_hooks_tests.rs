use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Hook {
    /// Before `publish_order` and the write transaction.
    BeforeTx,
    /// After the write transaction committed, before its publications are queued.
    AfterCommit,
    /// `publish_order` is held by another writer; fired before blocking on it.
    OrderContended,
    /// In the drain loop after one publication was delivered, outside `guarded`.
    AfterDeliver,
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
