//! A view of the system of its own: everything read-only except what the policy
//! names, private places hidden, other processes out of sight, and a network
//! that only has itself.
#![allow(unsafe_code)]

use std::{
    ffi::{CString, OsString},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::Path,
};

use rustix::{
    mount::{MountFlags, MountPropagationFlags, mount, mount_bind_recursive, mount_change},
    process::{getgid, getuid},
};

use super::{
    Policy,
    linux::{check, die_with_parent, drop_privileges, execute, exit_code, explain, fork, wait_for},
};

pub(super) fn run(policy: &Policy, directory: &Path, program: &[OsString]) -> io::Result<i32> {
    let (user, group) = (getuid().as_raw(), getgid().as_raw());
    let mut flags = libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC;
    if !policy.network {
        flags |= libc::CLONE_NEWNET;
    }
    // SAFETY: the helper has a single thread and shares nothing it relies on.
    check(unsafe { libc::unshare(flags) }, "namespaces")?;
    fs::write("/proc/self/setgroups", "deny").map_err(|error| explain("setgroups", error))?;
    fs::write("/proc/self/uid_map", format!("{user} {user} 1")).map_err(|error| explain("uid_map", error))?;
    fs::write("/proc/self/gid_map", format!("{group} {group} 1")).map_err(|error| explain("gid_map", error))?;

    // This process stays outside and reports how it ended. The first child is
    // the init of the new process namespace: when it ends, the kernel ends
    // everything else in there.
    if let Some(init) = fork()? {
        return wait_for(init).map(exit_code);
    }
    die_with_parent()?;
    if !policy.network {
        raise_loopback()?;
    }
    arrange_files(policy)?;
    std::env::set_current_dir(directory).map_err(|error| explain("working folder", error))?;
    if let Some(command) = fork()? {
        let code = wait_for(command).map(exit_code)?;
        std::process::exit(code);
    }
    drop_privileges()?;
    Err(execute(program))
}

fn arrange_files(policy: &Policy) -> io::Result<()> {
    let bind = |path: &Path| {
        mount_bind_recursive(path, path).map_err(|error| explain(&format!("bind {}", path.display()), error))
    };
    mount_change("/", MountPropagationFlags::PRIVATE | MountPropagationFlags::REC)
        .map_err(|error| explain("private mounts", error))?;

    for folder in &policy.writable {
        bind(folder)?;
    }
    set_read_only(Path::new("/"), true, true)?;
    for folder in &policy.writable {
        set_read_only(folder, false, false)?;
    }
    for path in &policy.protected {
        bind(path)?;
        set_read_only(path, true, true)?;
    }
    for path in &policy.hidden {
        hide(path)?;
    }

    // Programs expect both, and the old ones show other processes.
    let plain = MountFlags::NOSUID | MountFlags::NODEV;
    mount("proc", "/proc", "proc", plain | MountFlags::NOEXEC, None).map_err(|error| explain("/proc", error))?;
    if Path::new("/dev/shm").is_dir() {
        mount("tmpfs", "/dev/shm", "tmpfs", plain, None).map_err(|error| explain("/dev/shm", error))?;
    }
    Ok(())
}

fn hide(path: &Path) -> io::Result<()> {
    let hidden = if path.is_dir() {
        let flags = MountFlags::NOSUID | MountFlags::NODEV | MountFlags::RDONLY;
        mount("tmpfs", path, "tmpfs", flags, Some(c"size=4k,mode=555"))
    } else {
        mount_bind_recursive("/dev/null", path)
    };
    match hidden {
        // It disappeared after the policy was made.
        Err(rustix::io::Errno::NOENT) => Ok(()),
        result => result.map_err(|error| explain(&format!("hide {}", path.display()), error)),
    }
}

/// Changes only whether a mount can be written to and keeps its other flags.
fn set_read_only(path: &Path, read_only: bool, recursive: bool) -> io::Result<()> {
    #[repr(C)]
    #[derive(Default)]
    struct Attributes {
        set: u64,
        clear: u64,
        propagation: u64,
        user_namespace: u64,
    }
    const READ_ONLY: u64 = 1;
    let attributes = if read_only {
        Attributes { set: READ_ONLY, ..Default::default() }
    } else {
        Attributes { clear: READ_ONLY, ..Default::default() }
    };
    let flags = if recursive { libc::AT_RECURSIVE } else { 0 };
    let target = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: the path is a valid C string and the structure has the given size.
    let result = unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            libc::AT_FDCWD,
            target.as_ptr(),
            flags,
            &raw const attributes,
            size_of::<Attributes>(),
        )
    };
    check(result as libc::c_int, &format!("mount {}", path.display())).map(drop)
}

/// Lets programs in the sandbox talk to each other over localhost.
fn raise_loopback() -> io::Result<()> {
    // SAFETY: `request` is a valid interface request for both calls, and the
    // socket is closed at the end.
    unsafe {
        let socket = check(libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0), "socket")?;
        let mut request: libc::ifreq = std::mem::zeroed();
        request.ifr_name[0] = b'l' as libc::c_char;
        request.ifr_name[1] = b'o' as libc::c_char;
        request.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
        let result = libc::ioctl(socket, libc::SIOCSIFFLAGS as _, &raw const request);
        let result = check(result, "loopback");
        libc::close(socket);
        result.map(drop)
    }
}
