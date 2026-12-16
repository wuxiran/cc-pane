//! Track raw byte coordinates across rolling snapshots and reconnected streams.
//! Comparing whole snapshot prefixes mistakes normal front eviction for a gap.

#[derive(Debug, Default)]
pub struct OutputCursor {
    epoch: Option<u64>,
    end_seq: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CursorDelta {
    Unchanged,
    Data(String),
    Resync,
}

impl OutputCursor {
    pub fn recovery(&mut self, epoch: u64, end_seq: u64, data: &str) -> CursorDelta {
        let epoch_changed = self.epoch.is_some_and(|previous| previous != epoch);
        self.epoch = Some(epoch);
        if epoch_changed || self.end_seq.is_none() {
            self.end_seq = Some(end_seq);
            return CursorDelta::Resync;
        }
        // A recovery snapshot is authoritative; unlike a queued WS frame, a
        // backwards coordinate means the stream was reset and needs recovery.
        if self.end_seq.is_some_and(|previous| end_seq < previous) {
            self.end_seq = Some(end_seq);
            return CursorDelta::Resync;
        }
        self.stream(end_seq, data)
    }

    pub fn stream(&mut self, end_seq: u64, data: &str) -> CursorDelta {
        let previous = self.end_seq;
        if previous.is_some_and(|previous| end_seq <= previous) {
            return CursorDelta::Unchanged;
        }
        self.end_seq = Some(end_seq);
        let Some(start_seq) = end_seq.checked_sub(data.len() as u64) else {
            return CursorDelta::Resync;
        };
        let Some(previous) = previous else {
            return CursorDelta::Data(data.to_owned());
        };
        let Some(offset) = previous.checked_sub(start_seq) else {
            return CursorDelta::Resync;
        };
        match usize::try_from(offset)
            .ok()
            .and_then(|offset| data.get(offset..))
        {
            Some("") => CursorDelta::Unchanged,
            Some(delta) => CursorDelta::Data(delta.to_owned()),
            None => CursorDelta::Resync,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
#[path = "terminal_output_cursor_tests.rs"]
mod tests;
