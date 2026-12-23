//! For systems that don't let users create namespaces, such as Ubuntu with its
//! default settings. Landlock limits files; a system call filter takes away
//! sockets, and with them the network and other programs. Permissions and times of
//! files outside the project are the one thing Landlock leaves open.
#![allow(unsafe_code)]

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use landlock::{
    ABI, Access, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus, Scope,
};

use super::{
    Policy,
    linux::{
        check, die_with_parent, drop_privileges, execute, exit_code, explain, fork, ignore_stop_signals, wait_for,
    },
};

pub(super) fn run(policy: &Policy, directory: &Path, program: &[OsString]) -> io::Result<i32> {
    // Landlock can't exclude something from a writable folder, so protected
    // files are put back afterwards.
    let before: Vec<Snapshot> = policy.protected.iter().map(|path| Snapshot::take(path)).collect();
    ignore_stop_signals(true);
    if let Some(child) = fork()? {
        let code = wait_for(child).map(exit_code)?;
        for snapshot in before {
            if snapshot.restore()? {
                eprintln!("[Changes to {} were undone, because git runs programs from it.]", snapshot.path.display());
            }
        }
        return Ok(code);
    }
    ignore_stop_signals(false);
    die_with_parent()?;
    drop_privileges()?;
    limit_files(policy).map_err(io::Error::other)?;
    block_sockets(policy.network)?;
    std::env::set_current_dir(directory).map_err(|error| explain("working folder", error))?;
    Err(execute(program))
}

fn limit_files(policy: &Policy) -> Result<(), String> {
    fn text(error: impl std::fmt::Display) -> String {
        error.to_string()
    }
    let abi = ABI::V6;
    let all = AccessFs::from_all(abi);
    let mut rules = Ruleset::default()
        // Truncating files and similar came later than Landlock itself.
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(all)
        .map_err(text)?
        .scope(Scope::from_all(abi))
        .map_err(text)?
        .create()
        .map_err(text)?;
    let mut readable = Vec::new();
    around(Path::new("/"), &policy.hidden, &mut readable);
    let grants = readable
        .iter()
        .map(|path| (path, AccessFs::from_read(abi)))
        .chain(policy.writable.iter().map(|path| (path, all)));
    for (path, access) in grants {
        // Some places can't be opened; then the command can't either.
        let Ok(file) = PathFd::new(path) else { continue };
        let access = if path.is_dir() { access } else { access & AccessFs::from_file(abi) };
        rules = rules.add_rule(PathBeneath::new(file, access)).map_err(text)?;
    }
    for device in [
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/random",
        "/dev/urandom",
        "/dev/tty",
        "/dev/ptmx",
        "/dev/pts",
        "/dev/shm",
    ] {
        let path = Path::new(device);
        let Ok(file) = PathFd::new(path) else { continue };
        let access = if path.is_dir() { all } else { AccessFs::from_file(abi) };
        rules = rules.add_rule(PathBeneath::new(file, access)).map_err(text)?;
    }
    let status = rules.restrict_self().map_err(text)?;
    if status.ruleset == RulesetStatus::NotEnforced { Err("Landlock is not available".to_owned()) } else { Ok(()) }
}

/// The fewest folders that cover everything except the hidden places.
fn around(folder: &Path, hidden: &[PathBuf], found: &mut Vec<PathBuf>) {
    if hidden.iter().any(|place| place == folder) {
        return;
    }
    if !hidden.iter().any(|place| place.starts_with(folder)) {
        found.push(folder.to_owned());
        return;
    }
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        if !is_link {
            around(&entry.path(), hidden, found);
        }
    }
}

/// Makes creating a socket fail. With `network` only those that lead to other
/// programs on this machine. Pairs of connected sockets still work, because
/// programs use them between their own processes.
fn block_sockets(network: bool) -> io::Result<()> {
    #[cfg(target_arch = "x86_64")]
    const ARCHITECTURE: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCHITECTURE: u32 = 0xC000_00B7;
    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const EQUALS: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const AT_LEAST: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
    const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    let step = |code, value, yes, no| libc::sock_filter { code, jt: yes, jf: no, k: value };
    let refuse = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;

    let mut filter = [
        // Another architecture would have other numbers.
        step(LOAD, 4, 0, 0),
        step(EQUALS, ARCHITECTURE, 0, 7),
        step(LOAD, 0, 0, 0),
        // The x32 variants on x86-64.
        step(AT_LEAST, 0x4000_0000, 5, 0),
        // Can create sockets as well.
        step(EQUALS, libc::SYS_io_uring_setup as u32, 4, 0),
        step(EQUALS, libc::SYS_socket as u32, 0, 2),
        // The first argument of the call is the kind of socket.
        if network { step(LOAD, 16, 0, 0) } else { step(RETURN, refuse, 0, 0) },
        step(EQUALS, libc::AF_UNIX as u32, 1, 0),
        step(RETURN, libc::SECCOMP_RET_ALLOW, 0, 0),
        step(RETURN, refuse, 0, 0),
    ];
    let program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
    // SAFETY: the filter outlives the call, which copies it.
    let result =
        unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER as libc::c_ulong, &raw const program) };
    check(result, "system call filter").map(drop)
}

/// The content of a file or folder before the command ran.
struct Snapshot {
    path: PathBuf,
    files: Vec<(PathBuf, Vec<u8>, fs::Permissions)>,
}

impl Snapshot {
    fn take(path: &Path) -> Self {
        let mut files = Vec::new();
        collect(path, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Self { path: path.to_owned(), files }
    }

    /// Returns whether anything had changed.
    fn restore(&self) -> io::Result<bool> {
        if Self::take(&self.path).files == self.files {
            return Ok(false);
        }
        let is_folder = self.files.first().is_none_or(|(path, ..)| *path != self.path);
        if self.path.is_dir() && !self.path.is_symlink() {
            fs::remove_dir_all(&self.path)?;
        } else if self.path.is_symlink() || self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        if is_folder {
            fs::create_dir_all(&self.path)?;
        }
        for (path, content, permissions) in &self.files {
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder)?;
            }
            fs::write(path, content)?;
            fs::set_permissions(path, permissions.clone())?;
        }
        Ok(true)
    }
}

fn collect(path: &Path, files: &mut Vec<(PathBuf, Vec<u8>, fs::Permissions)>) {
    if path.is_dir() && !path.is_symlink() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            collect(&entry.path(), files);
        }
    } else if let (Ok(content), Ok(metadata)) = (fs::read(path), fs::metadata(path)) {
        files.push((path.to_owned(), content, metadata.permissions()));
    }
}
