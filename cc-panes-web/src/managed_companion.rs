//! The daemon retains the only writer to this child's stdin pipe. A lost writer
//! means exit even on systems without a kill-on-close job object.
use std::path::Path;

pub(super) fn watch_parent(companion: bool, config: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        companion && config.is_file(),
        "managed Web requires a companion configuration"
    );
    std::thread::Builder::new()
        .name("web-companion-parent".into())
        .spawn(|| {
            use std::io::Read;
            let _ = std::io::stdin().lock().read(&mut [0_u8; 1]);
            std::process::exit(0);
        })?;
    Ok(())
}
