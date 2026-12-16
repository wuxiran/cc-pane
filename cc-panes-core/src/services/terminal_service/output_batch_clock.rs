use std::time::{Duration, Instant};

const NORMAL_DELAY: Duration = Duration::from_millis(16);

/// A batch deadline must not slide forward whenever another small chunk arrives.
/// Keep the normal budget anchored to the first chunk in the batch.
#[derive(Default)]
pub(super) struct OutputBatchClock {
    deadline: Option<Instant>,
}

impl OutputBatchClock {
    pub(super) fn note_data(&mut self, now: Instant) {
        self.deadline.get_or_insert(now + NORMAL_DELAY);
    }

    pub(super) fn wait(&self, now: Instant) -> Duration {
        self.deadline.map_or(NORMAL_DELAY, |deadline| {
            deadline.saturating_duration_since(now)
        })
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }

    pub(super) fn clear(&mut self) {
        self.deadline = None;
    }
}

#[cfg(test)]
#[path = "output_batch_clock_tests.rs"]
mod tests;
