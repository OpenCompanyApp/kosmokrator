//! What both Linux sandboxes need.
#![allow(unsafe_code)]

use std::{
    ffi::{CString, OsString},
    io,
    os::unix::ffi::OsStrExt,
};

/// Turns the result of a system call into an error with its reason.
pub(super) fn check(result: libc::c_int, what: &str) -> io::Result<libc::c_int> {
    if result == -1 { Err(explain(what, io::Error::last_os_error())) } else { Ok(result) }
}

pub(super) fn explain(what: &str, error: impl Into<io::Error>) -> io::Error {
    let error = error.into();
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// Splits this process in two. The helper has a single thread, so both halves
/// can go on as usual. Returns the child in the parent.
pub(super) fn fork() -> io::Result<Option<libc::pid_t>> {
    // SAFETY: there are no other threads that could hold a lock.
    let child = check(unsafe { libc::fork() }, "fork")?;
    Ok((child != 0).then_some(child))
}

/// Makes sure this process does not outlive the one that started it.
pub(super) fn die_with_parent() -> io::Result<()> {
    // SAFETY: only sets a flag of this process.
    check(unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) }, "prctl").map(drop)
}

/// Replaces this process with the program. Returns only when that fails.
pub(super) fn execute(program: &[OsString]) -> io::Error {
    let words: Result<Vec<CString>, _> = program.iter().map(|word| CString::new(word.as_bytes())).collect();
    let Ok(words) = words else { return io::Error::from(io::ErrorKind::InvalidInput) };
    let mut pointers: Vec<*const libc::c_char> = words.iter().map(|word| word.as_ptr()).collect();
    pointers.push(std::ptr::null());
    // SAFETY: the pointers are valid C strings and the list ends with null.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::execvp(pointers[0], pointers.as_ptr());
    }
    explain(&program.first().map(|word| word.to_string_lossy()).unwrap_or_default(), io::Error::last_os_error())
}

/// Waits for a child, reaping any other process that ends in the meantime.
/// Returns its wait status.
pub(super) fn wait_for(child: libc::pid_t) -> io::Result<libc::c_int> {
    loop {
        let mut status = 0;
        // SAFETY: `status` is a valid place to write to.
        let ended = unsafe { libc::waitpid(-1, &raw mut status, 0) };
        if ended == child {
            return Ok(status);
        }
        if ended == -1 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(explain("waitpid", error));
            }
        }
    }
}

/// The exit code a shell would report.
pub(super) fn exit_code(status: libc::c_int) -> i32 {
    if libc::WIFSIGNALED(status) { 128 + libc::WTERMSIG(status) } else { libc::WEXITSTATUS(status) }
}

/// Ignores the signals that ask to stop, so that this process can clean up after
/// its child, which gets them too.
pub(super) fn ignore_stop_signals(ignore: bool) {
    let action = if ignore { libc::SIG_IGN } else { libc::SIG_DFL };
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: no handler is installed, only the default or none.
        unsafe { libc::signal(signal, action) };
    }
}

/// Gives up all special rights, also those that programs could bring back.
pub(super) fn drop_privileges() -> io::Result<()> {
    // SAFETY: these calls only take rights away from this process.
    unsafe {
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), "no_new_privs")?;
        // Fails for numbers above the last capability and without the right to
        // do it; in both cases there is nothing to take away.
        for capability in 0..64 {
            libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0);
        }
        libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0);
        #[repr(C)]
        struct Header {
            version: u32,
            pid: libc::c_int,
        }
        // Version 3 takes two sets of effective, permitted and inheritable.
        let header = Header { version: 0x2008_0522, pid: 0 };
        let nothing = [0_u32; 6];
        let result = libc::syscall(libc::SYS_capset, &raw const header, nothing.as_ptr());
        check(result as libc::c_int, "capset").map(drop)
    }
}
