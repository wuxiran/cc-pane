//! Explicit local integration of a clean, reviewed worktree. No ref rewriting,
//! auto-stash, cleanup or implicit choice of repository/instance.
use super::*;
use cc_panes_core::utils::{output_with_timeout, GIT_CHECKOUT_TIMEOUT};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(args);
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        cmd.env_remove(key);
    }
    let output = output_with_timeout(&mut cmd, GIT_CHECKOUT_TIMEOUT).map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim_end().to_owned())
        .map_err(|e| e.to_string())
}

fn clean_head(path: &Path) -> Result<String, String> {
    if !git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty()
    {
        return Err("worktree has uncommitted changes".into());
    }
    for state in [
        "MERGE_HEAD",
        "REVERT_HEAD",
        "CHERRY_PICK_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        let marker = git(path, &["rev-parse", "--git-path", state])?;
        if path.join(marker).exists() {
            return Err("unfinished Git operation".into());
        }
    }
    git(path, &["rev-parse", "--verify", "HEAD"])
}

fn root(path: &Path) -> Result<PathBuf, String> {
    PathBuf::from(git(path, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .map_err(|e| e.to_string())
}

pub(crate) fn inspect(path: &Path) -> Result<(), CliExit> {
    let head = clean_head(path).map_err(CliExit::conflict)?;
    let tree = git(path, &["rev-parse", &format!("{head}^{{tree}}")]).map_err(CliExit::source)?;
    print_json(&json!({"head":head,"tree":tree}))
}

struct Approval {
    project: PathBuf,
    head: String,
    tree: String,
}

fn approval(db: &Path, reviewer: &str) -> Result<Approval, String> {
    let db = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    db.query_row(
        "SELECT b.project_path,r.commit_id,r.tree_id FROM code_reviews r JOIN task_bindings b
         ON b.id=r.binding_id AND b.report_revision=r.revision AND b.session_id=r.session_id
         WHERE b.id=?1 AND b.status='completed' AND b.worker_kind='reviewer' AND r.verdict='approve'",
        [reviewer],|row|Ok(Approval{project:PathBuf::from(row.get::<_,String>(0)?),head:row.get(1)?,tree:row.get(2)?}))
        .map_err(|e|format!("no current approved review: {e}"))
}

fn integrate(
    target: &Path,
    source: &Path,
    expected: &str,
    review: &Approval,
) -> Result<Value, String> {
    let target = root(target)?;
    let source = root(source)?;
    if source == target || source != root(&review.project)? {
        return Err("review does not identify this source worktree".into());
    }
    let common = |p: &Path| {
        git(
            p,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
    };
    if common(&source)? != common(&target)? {
        return Err("different repositories".into());
    }
    let head = clean_head(&source)?;
    if head != review.head
        || git(&source, &["rev-parse", &format!("{head}^{{tree}}")])? != review.tree
    {
        return Err("review is stale: commit or tree changed".into());
    }
    git(&target, &["symbolic-ref", "-q", "HEAD"])?;
    let base = clean_head(&target)?;
    if base != expected || head == base || git(&target, &["merge-base", &base, &head])? != base {
        return Err("target moved or diverged; review the integrated tree first".into());
    }
    let title = format!("merge: CC-Panes reviewed tree {}", review.tree);
    git(
        &target,
        &[
            "merge",
            "--no-ff",
            "--no-edit",
            "--no-autostash",
            "--no-overwrite-ignore",
            "-m",
            &title,
            &head,
        ],
    )?;
    let merge = git(&target, &["rev-parse", "HEAD"])?;
    if git(&target, &["show", "-s", "--format=%P %T", &merge])?
        != format!("{base} {head} {}", review.tree)
    {
        return Err(format!(
            "unexpected result at {merge}; inspect the working tree"
        ));
    }
    Ok(json!({"before":base,"merge":merge,"tree":review.tree}))
}

pub(crate) fn merge(
    context: &CommandContext,
    target: &Path,
    source: &Path,
    expected: &str,
    reviewer: &str,
) -> Result<(), CliExit> {
    let dirs = candidates(context)?;
    let [dir] = dirs.as_slice() else {
        return Err(CliExit::argument("select --dev, --release or --data-dir"));
    };
    let review = approval(&dir.path.join("data.db"), reviewer).map_err(CliExit::conflict)?;
    print_json(&integrate(target, source, expected, &review).map_err(CliExit::conflict)?)
}

fn revert(target: &Path, merge: &str) -> Result<Value, String> {
    let target = root(target)?;
    git(&target, &["symbolic-ref", "-q", "HEAD"])?;
    if clean_head(&target)? != merge {
        return Err("only the current clean merge HEAD can be undone".into());
    }
    let parents = git(&target, &["show", "-s", "--format=%P", merge])?;
    let parents: Vec<_> = parents.split_whitespace().collect();
    let tree = git(&target, &["rev-parse", "HEAD^{tree}"])?;
    if parents.len() != 2
        || git(&target, &["show", "-s", "--format=%s", merge])?
            != format!("merge: CC-Panes reviewed tree {tree}")
        || git(&target, &["rev-parse", "HEAD^2^{tree}"])? != tree
    {
        return Err("not a CC-Panes reviewed merge".into());
    }
    let before = git(&target, &["rev-parse", "HEAD^1^{tree}"])?;
    git(&target, &["revert", "--no-edit", "-m", "1", merge])?;
    if git(&target, &["rev-parse", "HEAD^{tree}"])? != before {
        return Err("unexpected revert tree; inspect Git history".into());
    }
    Ok(json!({"reverted":merge,"head":clean_head(&target)?,"tree":before}))
}

pub(crate) fn undo(target: &Path, merge: &str) -> Result<(), CliExit> {
    print_json(&revert(target, merge).map_err(CliExit::conflict)?)
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
