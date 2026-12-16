//! Pi 与 Oh My Pi 的会话数据。OMP 是 Pi 的分支，格式相同，只有目录和来源标记不同。

use super::SessionStore;

pub(super) struct PiStore {
    cli: &'static str,
}

pub(super) static PI: PiStore = PiStore { cli: "pi" };
pub(super) static OMP: PiStore = PiStore { cli: "omp" };

impl SessionStore for PiStore {
    fn cli(&self) -> &'static str {
        self.cli
    }
}
