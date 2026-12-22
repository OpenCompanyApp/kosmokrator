//! Shell commands as processes: started apart from the user's terminal and
//! stopped with everything they left behind.

use std::{
    io,
    os::{fd::OwnedFd, unix::process::ExitStatusExt},
    path::Path,
    process::{self, ExitStatus, Stdio},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use kosmo_agent::Reach;
use kosmo_guard::Guard;
use rustix::process::{Pid, Signal, kill_process_group};
use tokio::{
    io::AsyncReadExt,
    net::unix::pipe,
    process::{Child, ChildStdin, Command},
    time::{MissedTickBehavior, interval, timeout},
};

use crate::capture::Capture;

/// How long a stopped command gets to clean up, for example git's lock files.
const GRACE: Duration = Duration::from_secs(2);

/// A command and everything it started. Stops all of it when dropped.
pub(crate) struct Running {
    child: Option<Child>,
    group: Option<Pid>,
    output: pipe::Receiver,
}

impl Running {
    pub fn start(guard: &Guard, reach: Reach, command: &str, directory: &Path, input: bool) -> io::Result<Self> {
        // One pipe for both streams keeps their lines in order.
        let (reader, writer) = io::pipe()?;
        let shell = match guard.contain(reach) {
            Some((sandbox, policy)) => sandbox.command(&policy, directory, "bash", &["-c", command]),
            None => {
                let mut shell = process::Command::new("bash");
                shell.args(["-c", command]).current_dir(directory);
                shell
            }
        };
        let mut shell = Command::from(shell);
        shell
            .stdin(if input { Stdio::piped() } else { Stdio::null() })
            .stdout(writer.try_clone()?)
            .stderr(writer)
            // Nothing may wait for a person or open a pager.
            .env("TERM", "dumb")
            .env("PAGER", "cat")
            .env("GIT_PAGER", "cat")
            .env("GIT_EDITOR", "true")
            .env("GIT_TERMINAL_PROMPT", "0");
        // SAFETY: `setsid` is a plain system call, which is allowed between fork and exec.
        #[allow(unsafe_code)]
        unsafe {
            // A session of its own cuts the command off from the user's terminal
            // and puts everything it starts in one process group.
            shell.pre_exec(|| Ok(rustix::process::setsid().map(drop)?));
        }
        let child = shell.spawn()?;
        let group = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        // `shell` holds the writing ends; the pipe only closes when they are gone.
        drop(shell);
        Ok(Self { child: Some(child), group, output: pipe::Receiver::from_owned_fd(OwnedFd::from(reader))? })
    }

    pub fn take_input(&mut self) -> Option<ChildStdin> {
        self.child.as_mut()?.stdin.take()
    }

    /// Collects the output until the command ends, or until `limit` is reached.
    /// Then stops whatever is left. Returns `None` when the limit came first.
    pub async fn finish(
        mut self,
        capture: &Mutex<Capture>,
        limit: impl Future<Output = ()>,
        mut on_change: impl FnMut(),
    ) -> io::Result<Option<ExitStatus>> {
        let mut child = self.child.take().expect("only taken here and when dropped");
        // Keeps the clean-up on drop working while the child is borrowed.
        let mut guarded = StopOnDrop { group: self.group, active: true };
        let push = |bytes: &[u8]| capture.lock().unwrap_or_else(PoisonError::into_inner).push(bytes);

        tokio::pin!(limit);
        let mut refresh = interval(Duration::from_millis(200));
        refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (mut changed, mut open) = (false, true);
        let mut buffer = vec![0; 16 * 1024];
        let status = loop {
            tokio::select! {
                biased;
                () = &mut limit => break None,
                read = self.output.read(&mut buffer), if open => match read {
                    Ok(0) | Err(_) => open = false,
                    Ok(count) => {
                        push(&buffer[..count]);
                        changed = true;
                    }
                },
                status = child.wait() => break Some(status?),
                _ = refresh.tick(), if changed => {
                    on_change();
                    changed = false;
                }
            }
        };
        guarded.active = false;
        stop(child, self.group).await;
        // Everything that could write is gone, so this only empties the pipe.
        while open && let Ok(Ok(count @ 1..)) = timeout(GRACE, self.output.read(&mut buffer)).await {
            push(&buffer[..count]);
        }
        Ok(status)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.child.is_some() {
            drop(StopOnDrop { group: self.group, active: true });
        }
    }
}

struct StopOnDrop {
    group: Option<Pid>,
    active: bool,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        signal(self.group, Signal::TERM);
        let group = self.group;
        // Tokio collects the child itself once it has ended.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if timeout(GRACE, gone(group)).await.is_err() {
                    signal(group, Signal::KILL);
                }
            });
        }
    }
}

async fn stop(mut child: Child, group: Option<Pid>) {
    if signal(group, Signal::TERM) {
        let _ = timeout(GRACE, async {
            let _ = child.wait().await;
            // The shell is gone; wait for what it left behind.
            gone(group).await;
        })
        .await;
        signal(group, Signal::KILL);
    }
    let _ = child.wait().await;
}

async fn gone(group: Option<Pid>) {
    while group.is_some_and(|group| rustix::process::test_kill_process_group(group).is_ok()) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Returns whether anything was there to receive the signal.
fn signal(group: Option<Pid>, signal: Signal) -> bool {
    group.is_some_and(|group| kill_process_group(group, signal).is_ok())
}

/// `None` when all went well.
pub(crate) fn describe(status: ExitStatus) -> Option<String> {
    match (status.code(), status.signal()) {
        (Some(0), _) => None,
        (Some(code), _) => Some(format!("Exit code: {code}")),
        (None, Some(signal)) => Some(format!("Ended by signal {signal}.")),
        (None, None) => Some("Ended for an unknown reason.".to_owned()),
    }
}
