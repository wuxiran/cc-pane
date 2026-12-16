use crate::utils::{output_with_timeout, AppError, AppResult};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Default)]
struct Changes {
    paths: HashSet<PathBuf>,
    error: Option<String>,
    /// The OS reported lost events, so `paths` may miss some.
    incomplete: bool,
}

/// Tracks writes as well as final contents, so editing then reverting during a
/// check cannot silently reuse the original fingerprint as a passing result.
pub(super) struct CodeObserver {
    watcher: RecommendedWatcher,
    classifier: JoinHandle<Changes>,
    #[cfg(unix)]
    baseline: Option<super::source_stamps::SourceStamps>,
    root: PathBuf,
    tracked: HashSet<PathBuf>,
}

impl CodeObserver {
    pub(super) fn start(root: &Path) -> AppResult<Self> {
        let tracked = tracked_paths(root)?;
        // Classifying paths runs Git. Doing that inside the notification callback
        // stalls delivery, and macOS then drops events ("user dropped") while a
        // build writes thousands of ignored files. The callback only queues; a
        // separate thread classifies. Events can still get lost on a starved
        // machine, so `finish` falls back to comparing file metadata.
        let (sink, events) = mpsc::channel();
        let watch_root = root.to_path_buf();
        let watch_tracked = tracked.clone();
        let classifier = std::thread::Builder::new()
            .name("verification-observer".into())
            .spawn(move || {
                let mut changes = Changes::default();
                let mut directories = HashMap::new();
                // Ends when the watcher, and with it the sender, is dropped.
                for event in events {
                    record_event(
                        &mut changes,
                        event,
                        &watch_root,
                        &watch_tracked,
                        &mut directories,
                    );
                }
                changes
            })?;
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let _ = sink.send(event);
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|error| AppError::from(error.to_string()))?;
        Ok(Self {
            watcher,
            classifier,
            // Only needed if events get lost; without it that stays Unknown.
            #[cfg(unix)]
            baseline: super::source_stamps::SourceStamps::capture(root).ok(),
            root: root.to_path_buf(),
            tracked,
        })
    }

    pub(super) fn finish(self) -> AppResult<bool> {
        // Let native notifications queued by the last process writes arrive.
        std::thread::sleep(Duration::from_millis(100));
        let Self {
            watcher,
            classifier,
            #[cfg(unix)]
            baseline,
            root,
            tracked,
        } = self;
        drop(watcher);
        let changes = classifier
            .join()
            .map_err(|_| AppError::from("Code observer stopped unexpectedly"))?;
        if let Some(error) = changes.error {
            return Err(AppError::from(error));
        }
        for path in &changes.paths {
            if relevant(path, &root, &tracked)? {
                return Ok(true);
            }
        }
        if !changes.incomplete {
            return Ok(false);
        }
        #[cfg(unix)]
        if let Some(baseline) = baseline {
            use super::source_stamps::{Comparison, SourceStamps};
            match baseline.compare(&SourceStamps::capture(&root)?) {
                Comparison::Unchanged => return Ok(false),
                Comparison::Changed => return Ok(true),
                Comparison::Inconclusive => {}
            }
        }
        Err("Filesystem change notifications were incomplete".into())
    }
}

fn relevant(path: &Path, root: &Path, tracked: &HashSet<PathBuf>) -> AppResult<bool> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Ok(false);
    };
    if relative.as_os_str().is_empty() {
        return Ok(false);
    }
    if relative.starts_with(".git") {
        return Ok(relative == Path::new(".git/HEAD") || relative.starts_with(".git/refs"));
    }
    if tracked.contains(relative) {
        return Ok(true);
    }
    // Native directory metadata events accompany ignored build output.
    if path.is_dir() {
        return Ok(false);
    }
    if tracked.iter().any(|tracked| tracked.starts_with(relative)) {
        return Ok(true);
    }
    let output = output_with_timeout(
        git_command(root)
            .args(["check-ignore", "-q", "--"])
            .arg(relative),
        Duration::from_secs(5),
    )?;
    match output.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(AppError::from("Could not classify changed code paths")),
    }
}

fn record_event(
    changes: &mut Changes,
    event: notify::Result<Event>,
    root: &Path,
    tracked: &HashSet<PathBuf>,
    directories: &mut HashMap<PathBuf, bool>,
) {
    if changes.error.is_some() {
        return; // Already inconclusive: just drain the queue.
    }
    let event = match event {
        Ok(event) if event.need_rescan() => {
            changes.incomplete = true;
            return;
        }
        Ok(event) => event,
        Err(error) => {
            changes.error = Some(error.to_string());
            return;
        }
    };
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        return;
    }
    for path in event.paths {
        match ignored_build_path(&path, root, tracked, directories) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                changes.error = Some(error.to_string());
                continue;
            }
        }
        if changes.paths.len() >= 4096 && !changes.paths.contains(&path) {
            changes.error = Some("Too many filesystem changes to verify code stability".into());
        } else {
            changes.paths.insert(path);
        }
    }
}

// Cache ignored parent directories before collecting events: a build can write
// thousands of target/node_modules files without consuming the code event cap.
fn ignored_build_path(
    path: &Path,
    root: &Path,
    tracked: &HashSet<PathBuf>,
    cache: &mut HashMap<PathBuf, bool>,
) -> AppResult<bool> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Ok(true);
    };
    if tracked.contains(relative) {
        return Ok(false);
    }
    if relative.starts_with(".git") {
        return Ok(relative != Path::new(".git/HEAD") && !relative.starts_with(".git/refs"));
    }
    if path.is_dir() {
        return Ok(true);
    }
    let Some(parent) = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(false);
    };
    // Outermost first: everything untracked below an ignored directory is
    // ignored too, so a whole target/ or node_modules/ costs one Git call.
    let mut directory = PathBuf::new();
    for component in parent.components() {
        directory.push(component);
        let ignored = match cache.get(&directory) {
            Some(ignored) => *ignored,
            None => {
                let ignored = ignored_directory(root, &directory)?;
                cache.insert(directory.clone(), ignored);
                ignored
            }
        };
        if ignored {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ignored_directory(root: &Path, directory: &Path) -> AppResult<bool> {
    let mut pattern = directory.as_os_str().to_os_string();
    pattern.push("/");
    let output = output_with_timeout(
        git_command(root)
            .args(["check-ignore", "-q", "--"])
            .arg(pattern),
        Duration::from_secs(5),
    )?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err("Could not classify changed code directories".into()),
    }
}

fn tracked_paths(root: &Path) -> AppResult<HashSet<PathBuf>> {
    let output = output_with_timeout(
        git_command(root).args(["ls-files", "-z"]),
        Duration::from_secs(10),
    )?;
    if !output.status.success() {
        return Err("Cannot inspect tracked verification paths".into());
    }
    let mut paths = HashSet::new();
    for bytes in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|bytes| !bytes.is_empty())
    {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(
            std::str::from_utf8(bytes)
                .map_err(|_| AppError::from("Verification path encoding is unsupported"))?,
        );
        paths.insert(path);
    }
    Ok(paths)
}

pub(super) fn git_command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(root);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(["-c", "core.hooksPath=/dev/null"]);
    command
}

#[cfg(test)]
#[path = "observer_tests.rs"]
mod tests;
