use std::io;
use std::mem::{size_of, MaybeUninit};

/// Darwin's killpg returns EPERM when its group contains only zombies: XNU
/// excludes SZOMB members before counting signal recipients (kern_sig.c).
/// Do not generalize that to real permission failures, or reap the owned group
/// leader early: its unreaped PID still protects the group against reuse.
pub(super) fn confirmed_finished_group(error: &io::Error, exited: bool, pgid: i32) -> bool {
    error.raw_os_error() == Some(libc::EPERM)
        && exited
        && group_members(pgid)
            .and_then(|members| all_members_finished(pgid, &members, process_status))
            .unwrap_or(false)
}

fn group_members(pgid: i32) -> io::Result<Vec<i32>> {
    let mut capacity = 32;
    loop {
        let mut members = vec![0i32; capacity];
        // The libproc wrapper returns a PID count, while its buffer size is bytes.
        // https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c
        let count = unsafe {
            libc::proc_listpgrppids(
                pgid,
                members.as_mut_ptr().cast(),
                (members.len() * size_of::<i32>()) as i32,
            )
        };
        if count <= 0 {
            return Err(io::Error::other(
                "Could not inspect verification process group",
            ));
        }
        if (count as usize) < members.len() {
            members.truncate(count as usize);
            return Ok(members);
        }
        // A full buffer can be truncated; never use it to assert complete cleanup.
        if capacity >= 32_768 {
            return Err(io::Error::other(
                "Verification process group listing was truncated",
            ));
        }
        capacity *= 2;
    }
}

fn process_status(pid: i32) -> io::Result<Option<(i32, u32)>> {
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // PROC_PIDTBSDINFO writes this public SDK layout. Darwin may report ESRCH
    // for zombies as well as reaped members; neither can execute further work.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        let error = io::Error::last_os_error();
        return if written == 0 && error.raw_os_error() == Some(libc::ESRCH) {
            Ok(None)
        } else {
            Err(io::Error::other(format!(
                "Could not inspect verification process {pid}: {error}"
            )))
        };
    }
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid as u32 {
        return Err(io::Error::other("Verification process identity changed"));
    }
    Ok(Some((info.pbi_pgid as i32, info.pbi_status)))
}

fn all_members_finished(
    pgid: i32,
    members: &[i32],
    mut status: impl FnMut(i32) -> io::Result<Option<(i32, u32)>>,
) -> io::Result<bool> {
    // The owned, unreaped leader must be present; empty/partial results are not proof.
    if !members.contains(&pgid) {
        return Ok(false);
    }
    for &pid in members {
        // waitid(WEXITED | WNOWAIT) already proved that the owned leader exited.
        // It remains unreaped throughout this check; proc_pidinfo may hide it.
        if pid == pgid {
            continue;
        }
        match status(pid)? {
            Some((group, libc::SZOMB)) if group == pgid => {}
            None => {} // Another member exited or was reaped after enumeration.
            _ => return Ok(false),
        }
    }
    Ok(true)
}

#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;
