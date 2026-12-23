//! `kosmo` in a real terminal: a pseudo-terminal whose other end is a [`VirtualTerminal`].

use std::{
    fs::File,
    io::{Read, Write},
    os::{fd::OwnedFd, unix::process::CommandExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use kosmo_tui::VirtualTerminal;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::{Pid, WaitId, WaitIdOptions, waitid},
    pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
    termios::{Winsize, tcsetwinsize},
};

use crate::support::Setup;

pub struct Screen {
    child: Child,
    master: File,
    _slave: OwnedFd,
    pub terminal: VirtualTerminal,
}

pub const ENTER: &str = "\r";
pub const ESCAPE: &str = "\x1b[27u";

impl Screen {
    /// Starts it without the intro, and waits until it can be used.
    pub fn start(setup: &Setup, arguments: &[&str]) -> Self {
        let mut screen = Self::open(setup, arguments);
        screen.shows("commands · : recipes");
        // Escape can only be told from other keys once the terminal has said it can.
        screen.send("\x1b[?0u");
        screen
    }

    pub fn open(setup: &Setup, arguments: &[&str]) -> Self {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave: OwnedFd = File::options().read(true).write(true).open(name.to_str().unwrap()).unwrap().into();
        // macOS only takes a size once this side is open.
        tcsetwinsize(&slave, Winsize { ws_row: 40, ws_col: 110, ws_xpixel: 0, ws_ypixel: 0 }).unwrap();
        let mut command = setup.command(arguments);
        command
            .env("COLORTERM", "truecolor")
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8")
            .env("EDITOR", format!("sh {} --wait", setup.path("editor").display()))
            .process_group(0)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()));
        let child = command.spawn().unwrap();
        let terminal = VirtualTerminal::new(110, 40);
        Self { child, master: master.into(), _slave: slave, terminal }
    }

    pub fn text(&self) -> String {
        self.terminal.text().iter().map(|line| line.trim_end().to_owned() + "\n").collect()
    }

    /// Takes in what the program writes. False when it wrote nothing for a moment.
    pub fn read(&mut self) -> bool {
        let mut ready = [PollFd::new(&self.master, PollFlags::IN)];
        let short = Timespec { tv_sec: 0, tv_nsec: 50_000_000 };
        if poll(&mut ready, Some(&short)).unwrap() == 0 || !ready[0].revents().contains(PollFlags::IN) {
            return false;
        }
        let mut buffer = [0; 65536];
        let length = self.master.read(&mut buffer).unwrap();
        self.terminal.feed(&buffer[..length]);
        true
    }

    /// Whether the last frame has not arrived completely.
    fn in_a_frame(&self) -> bool {
        self.terminal.written.rfind("\x1b[?2026h") > self.terminal.written.rfind("\x1b[?2026l")
    }

    #[track_caller]
    pub fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.in_a_frame() || !done(self) {
            assert!(Instant::now() < end, "no {what} on:\n{}", self.text());
            self.read();
        }
    }

    #[track_caller]
    pub fn shows(&mut self, text: &str) {
        self.wait(text, |screen| screen.text().contains(text));
    }

    #[track_caller]
    pub fn hides(&mut self, text: &str) {
        self.wait(&format!("end of {text}"), |screen| !screen.text().contains(text));
    }

    /// Waits for the program that comes after this one.
    #[track_caller]
    pub fn starts_again(&mut self) {
        self.wait("new start", |screen| screen.terminal.written.matches("\x1b[?1049h").count() > 1);
        self.shows(": recipes");
    }

    pub fn send(&mut self, keys: &str) {
        self.master.write_all(keys.as_bytes()).unwrap();
    }

    pub fn signal(&self, name: &str) {
        let id = self.child.id().to_string();
        assert!(Command::new("kill").args([&format!("-{name}"), &id]).status().unwrap().success());
    }

    /// Waits until the program has ended, and returns its exit code and what is left on the screen.
    #[track_caller]
    pub fn end(mut self) -> (Option<i32>, String) {
        self.wait("end", |screen| {
            let peek = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            waitid(WaitId::Pid(Pid::from_child(&screen.child)), peek).unwrap().is_some()
        });
        while self.read() {}
        let code = self.child.wait().unwrap().code();
        (code, self.text())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}
