//! The demo in a real terminal: a pseudo-terminal whose other end is a [`VirtualTerminal`].

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use kosmo_tui::{Mode, VirtualTerminal};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, WaitOptions, kill_process, waitid, waitpid};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};

#[path = "../examples/demo.rs"]
mod demo;

const CHILD: &str = "KOSMO_TUI_DEMO";

/// Runs the demo when started by [`Session::start`]; does nothing otherwise.
#[test]
fn child() {
    let Ok(mode) = std::env::var(CHILD) else { return };
    let mode = if mode == "fullscreen" { Mode::Fullscreen } else { Mode::Inline };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(demo::run(mode)).unwrap();
    // Not back to the test harness, which would print.
    std::process::exit(0);
}

struct Session {
    child: Child,
    master: File,
    slave: OwnedFd,
    screen: VirtualTerminal,
}

fn size(columns: u16, rows: u16) -> Winsize {
    Winsize { ws_row: rows, ws_col: columns, ws_xpixel: 0, ws_ypixel: 0 }
}

impl Session {
    fn start(mode: &str) -> Self {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave: OwnedFd = File::options().read(true).write(true).open(name.to_str().unwrap()).unwrap().into();
        // macOS only takes a size once this side is open.
        tcsetwinsize(&slave, size(60, 20)).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["child", "--exact", "--nocapture", "--quiet"])
            .env(CHILD, mode)
            .env("COLORTERM", "truecolor")
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_TTY")
            // Stopping stops the whole group, which must not be the test's.
            .process_group(0)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let screen = VirtualTerminal::new(60, 20);
        Self { child, master: master.into(), slave, screen }
    }

    /// Whether the last frame has not arrived completely.
    fn in_a_frame(&self) -> bool {
        self.screen.written.rfind("\x1b[?2026h") > self.screen.written.rfind("\x1b[?2026l")
    }

    /// Reads what the program writes until `done`.
    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.in_a_frame() || !done(self) {
            assert!(Instant::now() < end, "no {what} on:\n{}", self.screen.text().join("\n"));
            let mut ready = [PollFd::new(&self.master, PollFlags::IN)];
            let short = Timespec { tv_sec: 0, tv_nsec: 50_000_000 };
            if poll(&mut ready, Some(&short)).unwrap() == 0 || !ready[0].revents().contains(PollFlags::IN) {
                continue;
            }
            let mut buffer = [0; 65536];
            let length = self.master.read(&mut buffer).unwrap();
            self.screen.feed(&buffer[..length]);
        }
    }

    fn shows(&mut self, text: &str) {
        self.wait(text, |session| session.screen.text().join("\n").contains(text));
    }

    fn send(&mut self, keys: &str) {
        self.master.write_all(keys.as_bytes()).unwrap();
    }

    fn is_raw(&self) -> bool {
        !tcgetattr(&self.slave).unwrap().local_modes.contains(LocalModes::ICANON)
    }

    fn end(mut self) -> Vec<String> {
        self.send("\x03");
        // Reading goes on, as a program cannot leave before the terminal took all it wrote.
        self.wait("end", |session| {
            let pid = Pid::from_child(&session.child);
            let peek = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            waitid(WaitId::Pid(pid), peek).unwrap().is_some()
        });
        assert!(self.child.wait().unwrap().success());
        assert!(!self.is_raw());
        self.screen.scrollback().into_iter().chain(self.screen.text()).map(|line| line.trim_end().to_owned()).collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[test]
fn a_conversation_in_the_scrollback() {
    let mut session = Session::start("inline");
    session.shows("Say something");
    assert!(session.is_raw());
    assert!(session.screen.written.contains("\x1b[?u"), "asks for the keyboard protocol");

    // Shift+Enter can only be told from Enter once the terminal has said it can.
    session.send("\x1b[?0u");
    session.wait("kitty keyboard", |session| session.screen.written.contains("\x1b[>5u"));
    session.send("hello\x1b[13;2uworld");
    session.shows("world");
    session.send("\r");
    session.shows("❯ hello");
    session.shows("Thinking");
    session.wait("the end of the answer", |session| !session.screen.text().join("\n").contains("Thinking"));

    session.send("\x10");
    session.shows("Insert a planet");
    session.send("\x1b[B\r");
    session.shows("venus");

    let lines = session.end();
    let count = |text: &str| lines.iter().filter(|line| line.contains(text)).count();
    for text in ["❯ hello", "What this is", "Styles cascade", "println!", "ends it"] {
        assert_eq!(count(text), 1, "{text} in\n{}", lines.join("\n"));
    }
    assert_eq!(count("Insert a planet") + count("Thinking"), 0);
}

#[test]
fn the_whole_window() {
    let mut session = Session::start("fullscreen");
    session.shows("Say something");
    session.send("hi\r");
    session.shows("ends it");
    // The wheel scrolls back, and a smaller window still shows the end of the page.
    session.send(&"\x1b[<64;5;5M".repeat(20));
    session.shows("What this is");
    session.screen.resize(40, 10);
    tcsetwinsize(&session.master, size(40, 10)).unwrap();
    kill_process(Pid::from_child(&session.child), Signal::WINCH).unwrap();
    session.wait("a smaller frame", |session| session.screen.written.contains("\x1b[10;1H\x1b[2K"));
    session.shows("Ctrl+P list");
    assert!(session.screen.written.contains("\x1b[?1049h"));
    session.end();
}

#[test]
fn stopping_gives_the_terminal_back() {
    let mut session = Session::start("inline");
    session.shows("Say something");
    session.send("draft");
    session.shows("draft");
    session.screen.written.clear();
    session.send("\x1a");
    let pid = Pid::from_child(&session.child);
    session.wait("the stop", |_| {
        let status = waitpid(Some(pid), WaitOptions::UNTRACED | WaitOptions::NOHANG).unwrap();
        status.is_some_and(|(_, status)| status.stopped())
    });
    assert!(!session.is_raw());
    kill_process(pid, Signal::CONT).unwrap();
    session.wait("the draft again", |session| session.screen.written.matches("draft").count() == 1 && session.is_raw());
    session.send("ed");
    session.shows("drafted");
    session.end();
}
