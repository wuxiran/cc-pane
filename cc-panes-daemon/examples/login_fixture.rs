//! Initializes a new database for scripts/accept-route-b-login.mjs only.
use cc_panes_core::repository::Database;
use std::{fs::OpenOptions, path::PathBuf};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    anyhow::ensure!(args.next().as_deref() == Some(std::ffi::OsStr::new("--seed")));
    let file = PathBuf::from(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("missing fixture path"))?,
    );
    anyhow::ensure!(args.next().is_none() && file.is_absolute());
    let root = std::env::current_dir()?.canonicalize()?;
    anyhow::ensure!(root
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.starts_with("ccpanes-rb-login-")));
    anyhow::ensure!(
        file == root.join("test data/data.db")
            && file.parent().unwrap().canonicalize()? == root.join("test data")
    );
    drop(
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&file)?,
    );
    drop(Database::new(file)?);
    Ok(())
}
